use crate::folder_icons::sync_folder_icon_theme;
pub use crate::folder_icons::{FolderColor, FolderPalette};
use crate::fs_util::write_or_plan;
use crate::ini::{get_key, remove_key, update_sections};
use crate::paths::KansoPaths;
use crate::wayfire_ipc_call;
use kanso_wayfire_ipc::discover_socket as discover_wayfire_socket;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub const fn base_icon_theme(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Kanso-Dark",
            ThemeMode::Light => "Kanso-Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcrylicPreset {
    Subtle,
    Standard,
    Performance,
}

impl AcrylicPreset {
    pub const ALL: [Self; 3] = [Self::Subtle, Self::Standard, Self::Performance];

    pub fn label(self) -> &'static str {
        match self {
            Self::Subtle => "Subtle",
            Self::Standard => "Standard",
            Self::Performance => "Performance",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Subtle => "Light frosted glass with minimal grain and gentle blur.",
            Self::Standard => "Balanced Kanso OS Acrylic look (crisp grain, rich depth).",
            Self::Performance => {
                "Fully opaque windows with blur and transparency disabled for maximum GPU efficiency."
            }
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "subtle" => Some(Self::Subtle),
            "standard" | "default" => Some(Self::Standard),
            "performance" | "low-blur" | "opaque" => Some(Self::Performance),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HsvColor {
    /// Hue in degrees (`0.0..=360.0`).
    pub h: f64,
    /// Saturation (`0.0..=1.0`).
    pub s: f64,
    /// Value / brightness (`0.0..=1.0`).
    pub v: f64,
}

impl HsvColor {
    pub fn new(h: f64, s: f64, v: f64) -> Self {
        Self {
            h: h.rem_euclid(360.0),
            s: s.clamp(0.0, 1.0),
            v: v.clamp(0.0, 1.0),
        }
    }

    pub fn to_rgba(self) -> RgbaColor {
        RgbaColor::from_hsv(self.h, self.s, self.v)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RgbaColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl RgbaColor {
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_rgb_u8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
            a: 1.0,
        }
    }

    /// Parses `#RGB`, `RGB`, `#RRGGBB`, `RRGGBB`, `#RRGGBBAA`, or `RRGGBBAA` hex color strings.
    pub fn from_hex_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self::from_rgb_u8(r, g, b))
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f64 / 255.0;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f64 / 255.0;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f64 / 255.0;
                let a = if hex.len() == 8 {
                    u8::from_str_radix(&hex[6..8], 16).ok()? as f64 / 255.0
                } else {
                    1.0
                };
                Some(Self { r, g, b, a })
            }
            _ => None,
        }
    }

    pub fn from_hsv(h: f64, s: f64, v: f64) -> Self {
        let h = h.rem_euclid(360.0);
        let s = s.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let c = v * s;
        let hp = h / 60.0;
        let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
        let m = v - c;
        let (r1, g1, b1) = match hp.floor() as i32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        Self {
            r: (r1 + m).clamp(0.0, 1.0),
            g: (g1 + m).clamp(0.0, 1.0),
            b: (b1 + m).clamp(0.0, 1.0),
            a: 1.0,
        }
    }

    pub fn to_hsv(self) -> HsvColor {
        let r = self.r.clamp(0.0, 1.0);
        let g = self.g.clamp(0.0, 1.0);
        let b = self.b.clamp(0.0, 1.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let v = max;
        let s = if max <= 1e-12 { 0.0 } else { delta / max };
        let h = if delta <= 1e-12 {
            0.0
        } else if (max - r).abs() <= 1e-12 {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() <= 1e-12 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        HsvColor::new(h, s, v)
    }

    pub fn from_wayfire_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches('\\');
        if trimmed.starts_with('#') {
            return Self::from_hex_str(trimmed);
        }
        let parts: Vec<f64> = trimmed
            .split_whitespace()
            .filter_map(|p| p.parse::<f64>().ok())
            .collect();
        if parts.len() >= 3 {
            Some(Self {
                r: parts[0].clamp(0.0, 1.0),
                g: parts[1].clamp(0.0, 1.0),
                b: parts[2].clamp(0.0, 1.0),
                a: parts.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0),
            })
        } else {
            None
        }
    }

    pub fn to_wayfire_str(self) -> String {
        format!(
            "{:.3} {:.3} {:.3} {:.3}",
            self.r.clamp(0.0, 1.0),
            self.g.clamp(0.0, 1.0),
            self.b.clamp(0.0, 1.0),
            self.a.clamp(0.0, 1.0)
        )
    }

    pub fn with_alpha(self, alpha: f64) -> Self {
        Self {
            a: alpha.clamp(0.0, 1.0),
            ..self
        }
    }

    /// Returns a premultiplied-alpha color matching Wayfire's `wf::color_t` / `OpenGL::clear`
    /// blending contract (`r * a, g * a, b * a, a`).
    pub fn premultiplied_with_alpha(self, alpha: f64) -> Self {
        let a = alpha.clamp(0.0, 1.0);
        Self {
            r: (self.r * a).clamp(0.0, 1.0),
            g: (self.g * a).clamp(0.0, 1.0),
            b: (self.b * a).clamp(0.0, 1.0),
            a,
        }
    }

    pub fn to_rgb_u8(self) -> (u8, u8, u8) {
        (
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    pub fn relative_luminance(self) -> f64 {
        fn linearize(channel_u8: u8) -> f64 {
            let c = channel_u8 as f64 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        let (r, g, b) = self.to_rgb_u8();
        0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0721 * linearize(b)
    }

    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    pub fn contrasting_fg_hex(self) -> &'static str {
        let dark_fg = Self::from_rgb_u8(0x14, 0x14, 0x14);
        let light_fg = Self::from_rgb_u8(0xff, 0xff, 0xff);
        if self.contrast_ratio(dark_fg) >= self.contrast_ratio(light_fg) {
            "#141414"
        } else {
            "#ffffff"
        }
    }

    pub fn to_hex(self) -> String {
        let (r, g, b) = self.to_rgb_u8();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn to_hex_upper(self) -> String {
        let (r, g, b) = self.to_rgb_u8();
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

/// Curated Kanso OS adaptive accent color pairs that automatically switch shade between Light and Dark themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentPreset {
    Cobalt,
    Ice,
    Sage,
    Iris,
    Rose,
    Amber,
    Copper,
    Graphite,
}

impl AccentPreset {
    pub const ALL: [Self; 8] = [
        Self::Cobalt,
        Self::Ice,
        Self::Sage,
        Self::Iris,
        Self::Rose,
        Self::Amber,
        Self::Copper,
        Self::Graphite,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cobalt => "Cobalt",
            Self::Ice => "Ice",
            Self::Sage => "Sage",
            Self::Iris => "Iris",
            Self::Rose => "Rose",
            Self::Amber => "Amber",
            Self::Copper => "Copper",
            Self::Graphite => "Graphite",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Cobalt => "Crisp focus rings and primary actions",
            Self::Ice => "Cool, airy feel that matches frosted glass refraction",
            Self::Sage => "Low-fatigue productivity; pairs cleanly with muted wallpapers",
            Self::Iris => "Refined creative tone without harsh neon saturation",
            Self::Rose => "Expressive warmth without triggering \"error red\" reflexes",
            Self::Amber => "Warm metallic glow on dark smoked glass",
            Self::Copper => "Grounded, editorial warmth on neutral desktops",
            Self::Graphite => {
                "Default system anchor; pure minimalism that lets wallpaper blur supply all the color"
            }
        }
    }

    pub const fn light_color(self) -> RgbaColor {
        match self {
            Self::Cobalt => RgbaColor::from_rgb_u8(0x25, 0x63, 0xEB),
            Self::Ice => RgbaColor::from_rgb_u8(0x08, 0x91, 0xB2),
            Self::Sage => RgbaColor::from_rgb_u8(0x0D, 0x94, 0x88),
            Self::Iris => RgbaColor::from_rgb_u8(0x6D, 0x28, 0xD9),
            Self::Rose => RgbaColor::from_rgb_u8(0xE1, 0x1D, 0x48),
            Self::Amber => RgbaColor::from_rgb_u8(0xD9, 0x77, 0x06),
            Self::Copper => RgbaColor::from_rgb_u8(0xC2, 0x41, 0x0C),
            Self::Graphite => RgbaColor::from_rgb_u8(0x3F, 0x3F, 0x46),
        }
    }

    pub const fn dark_color(self) -> RgbaColor {
        match self {
            Self::Cobalt => RgbaColor::from_rgb_u8(0x44, 0x99, 0xFF),
            Self::Ice => RgbaColor::from_rgb_u8(0x65, 0xCC, 0xC4),
            Self::Sage => RgbaColor::from_rgb_u8(0x94, 0xEA, 0x99),
            Self::Iris => RgbaColor::from_rgb_u8(0xE7, 0x9A, 0xD4),
            Self::Rose => RgbaColor::from_rgb_u8(0xED, 0x1F, 0x4D),
            Self::Amber => RgbaColor::from_rgb_u8(0xF3, 0xD7, 0x91),
            Self::Copper => RgbaColor::from_rgb_u8(0xBE, 0x86, 0x60),
            Self::Graphite => RgbaColor::from_rgb_u8(0xE4, 0xE4, 0xE7),
        }
    }

    pub const fn color_for_mode(self, mode: ThemeMode) -> RgbaColor {
        match mode {
            ThemeMode::Dark => self.dark_color(),
            ThemeMode::Light => self.light_color(),
        }
    }

    pub const fn light_hex(self) -> &'static str {
        match self {
            Self::Cobalt => "#2563EB",
            Self::Ice => "#0891B2",
            Self::Sage => "#0D9488",
            Self::Iris => "#6D28D9",
            Self::Rose => "#E11D48",
            Self::Amber => "#D97706",
            Self::Copper => "#C2410C",
            Self::Graphite => "#3F3F46",
        }
    }

    pub const fn dark_hex(self) -> &'static str {
        match self {
            Self::Cobalt => "#4499FF",
            Self::Ice => "#65CCC4",
            Self::Sage => "#94EA99",
            Self::Iris => "#E79AD4",
            Self::Rose => "#ED1F4D",
            Self::Amber => "#F3D791",
            Self::Copper => "#BE8660",
            Self::Graphite => "#E4E4E7",
        }
    }

    pub const fn hex_for_mode(self, mode: ThemeMode) -> &'static str {
        match mode {
            ThemeMode::Dark => self.dark_hex(),
            ThemeMode::Light => self.light_hex(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cobalt" => Some(Self::Cobalt),
            "ice" => Some(Self::Ice),
            "sage" => Some(Self::Sage),
            "iris" => Some(Self::Iris),
            "rose" => Some(Self::Rose),
            "amber" => Some(Self::Amber),
            "copper" => Some(Self::Copper),
            "graphite" | "default" => Some(Self::Graphite),
            _ => None,
        }
    }

    pub fn from_color_for_mode(mode: ThemeMode, color: RgbaColor) -> Option<Self> {
        let rgb = color.to_rgb_u8();
        Self::ALL
            .into_iter()
            .find(|p| p.color_for_mode(mode).to_rgb_u8() == rgb)
    }

    pub fn from_pair(dark: RgbaColor, light: RgbaColor) -> Option<Self> {
        let drgb = dark.to_rgb_u8();
        let lrgb = light.to_rgb_u8();
        Self::ALL
            .into_iter()
            .find(|p| p.dark_color().to_rgb_u8() == drgb && p.light_color().to_rgb_u8() == lrgb)
    }
}

pub const DEFAULT_ACCENT_DARK: RgbaColor = AccentPreset::Graphite.dark_color();
pub const DEFAULT_ACCENT_LIGHT: RgbaColor = AccentPreset::Graphite.light_color();
pub const DEFAULT_ACCENT_COLOR: RgbaColor = DEFAULT_ACCENT_DARK;
pub const FIXED_OUTLINE_WIDTH: f64 = 1.0;
pub const DEFAULT_TOP_BEVEL_WIDTH: f64 = 2.0;
pub const DEFAULT_OUTLINE_DARK: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.160);
pub const DEFAULT_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.200);
pub const DEFAULT_SHELL_OUTLINE_DARK: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.110);
pub const DEFAULT_SHELL_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.200);
pub const DEFAULT_BEVEL_DARK: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.150);
pub const DEFAULT_BEVEL_LIGHT: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.780);
pub const DEFAULT_TINT_DARK: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.000);
pub const DEFAULT_TINT_LIGHT: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.060);

// Versioned legacy v1 defaults used exclusively for value-guarded home migration so future
// palette adjustments never alter v1 -> v2 upgrade detection.
const LEGACY_V1_SURFACE_OPACITY: f64 = 0.50;
const LEGACY_V1_INNER_OPACITY: f64 = 0.35;
const LEGACY_V1_KAWASE_OFFSET: f64 = 2.00;
const LEGACY_V1_KAWASE_ITERATIONS: i32 = 3;
const LEGACY_V1_KAWASE_DEGRADE: i32 = 3;
const LEGACY_V1_NOISE_STRENGTH: f64 = 0.020;
const LEGACY_V1_VIBRANCY: f64 = 0.25;
const LEGACY_V1_CONTRAST: f64 = 1.00;
const LEGACY_V1_TINT_LIGHT: RgbaColor = RgbaColor::new(0.957, 0.965, 0.980, 0.000);
const LEGACY_V1_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.180);
const LEGACY_V1_SHELL_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.110);
const LEGACY_V1_BEVEL_LIGHT: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.150);

/// Per-mode Acrylic surface opacities and Wayfire GLES2 Kawase glass shader parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AcrylicMaterial {
    /// Glass surface background opacity in `tokens-*.css`, `pixdecor`, `foot`, and `Kvantum` (`0.00..=1.00`).
    pub surface_opacity: f64,
    /// Inner window section opacity (`@kanso_bg_elevated`: cards, sidebars, headers) (`0.00..=1.00`).
    pub inner_surface_opacity: f64,
    pub kawase_offset: f64,
    pub kawase_iterations: i32,
    pub kawase_degrade: i32,
    pub noise_strength: f64,
    pub vibrancy: f64,
    pub contrast: f64,
}

pub const DEFAULT_MATERIAL_DARK: AcrylicMaterial = AcrylicMaterial {
    surface_opacity: 0.50,
    inner_surface_opacity: 0.35,
    kawase_offset: 3.00,
    kawase_iterations: 2,
    kawase_degrade: 4,
    noise_strength: 0.020,
    vibrancy: 0.25,
    contrast: 1.00,
};

pub const DEFAULT_MATERIAL_LIGHT: AcrylicMaterial = AcrylicMaterial {
    surface_opacity: 0.82,
    inner_surface_opacity: 0.55,
    kawase_offset: 2.00,
    kawase_iterations: 2,
    kawase_degrade: 4,
    noise_strength: 0.015,
    vibrancy: 0.12,
    contrast: 0.96,
};

impl AcrylicMaterial {
    pub const fn default_for(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => DEFAULT_MATERIAL_DARK,
            ThemeMode::Light => DEFAULT_MATERIAL_LIGHT,
        }
    }

    pub fn clamped(self) -> Self {
        Self {
            surface_opacity: self.surface_opacity.clamp(0.00, 1.00),
            inner_surface_opacity: self.inner_surface_opacity.clamp(0.00, 1.00),
            kawase_offset: self.kawase_offset.clamp(0.0, 10.0),
            kawase_iterations: self.kawase_iterations.clamp(0, 6),
            kawase_degrade: self.kawase_degrade.clamp(1, 6),
            noise_strength: self.noise_strength.clamp(0.0, 0.2),
            vibrancy: self.vibrancy.clamp(-1.0, 2.0),
            contrast: self.contrast.clamp(0.5, 2.0),
        }
    }
}

/// Resolves an accent-tinted text hex color guaranteed to reach >= 4.5:1 WCAG contrast
/// against the mode's worst-case text-bearing surfaces (opaque and composited over black).
pub fn accent_text_hex_for_mode(mode: ThemeMode, accent: RgbaColor) -> String {
    let (target_fg, surfaces) = match mode {
        ThemeMode::Dark => (
            RgbaColor::from_rgb_u8(0xf2, 0xf2, 0xf2),
            [
                RgbaColor::from_rgb_u8(0x28, 0x28, 0x28),
                RgbaColor::from_rgb_u8(0x18, 0x18, 0x18),
            ],
        ),
        ThemeMode::Light => (
            RgbaColor::from_rgb_u8(0x18, 0x18, 0x18),
            [
                RgbaColor::from_rgb_u8(0xca, 0xca, 0xca),
                RgbaColor::from_rgb_u8(0xf6, 0xf6, 0xf6),
            ],
        ),
    };
    let passes = |c: RgbaColor| {
        surfaces
            .iter()
            .all(|&bg| c.contrast_ratio(bg) >= 4.5 - 1e-6)
    };
    if passes(accent) {
        return accent.to_hex();
    }
    let (ar, ag, ab) = accent.to_rgb_u8();
    let (fr, fg, fb) = target_fg.to_rgb_u8();
    for step in 1..=32 {
        let t = step as f64 / 32.0;
        let mix = |a: u8, b: u8| ((a as f64) * (1.0 - t) + (b as f64) * t).round() as u8;
        let cand = RgbaColor::from_rgb_u8(mix(ar, fr), mix(ag, fg), mix(ab, fb));
        if passes(cand) {
            return cand.to_hex();
        }
    }
    target_fg.to_hex()
}

/// Derives the unfocused window outline color by dimming the active outline opacity proportionally.
pub fn inactive_outline_for_mode(mode: ThemeMode, active: RgbaColor) -> RgbaColor {
    let ratio = match mode {
        ThemeMode::Dark => 0.090 / 0.160,
        ThemeMode::Light => 0.110 / 0.200,
    };
    active.with_alpha((active.a.clamp(0.0, 1.0) * ratio).clamp(0.0, 1.0))
}

/// Derives the unfocused window top bevel color by dimming the active bevel opacity proportionally.
pub fn inactive_bevel_for_mode(mode: ThemeMode, active: RgbaColor) -> RgbaColor {
    let ratio = match mode {
        ThemeMode::Dark => 0.160 / 0.360,
        ThemeMode::Light => 0.420 / 0.780,
    };
    active.with_alpha((active.a.clamp(0.0, 1.0) * ratio).clamp(0.0, 1.0))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AcrylicConfig {
    pub mode: ThemeMode,
    /// Accent color active in Dark mode (`tokens-dark.css`).
    pub accent_dark: RgbaColor,
    /// Accent color active in Light mode (`tokens-light.css`).
    pub accent_light: RgbaColor,
    /// When true, custom color edits apply identically to both Light and Dark themes.
    pub accent_same_for_both: bool,
    /// Controls whether desktop/Thunar folder icons match the active system accent or stay neutral gray.
    pub folder_color: FolderColor,
    /// Per-theme surface opacities and Kawase glass parameters for Dark mode.
    pub material_dark: AcrylicMaterial,
    /// Per-theme surface opacities and Kawase glass parameters for Light mode.
    pub material_light: AcrylicMaterial,
    /// Per-theme Acrylic tint RGB + alpha for Dark mode (persisted in `appearance.ini [tint]`).
    pub tint_dark: RgbaColor,
    /// Per-theme Acrylic tint RGB + alpha for Light mode (persisted in `appearance.ini [tint]`).
    pub tint_light: RgbaColor,
    /// Compositor-level opacity applied live to unfocused, non-exempt windows (0.40..=1.00).
    /// The currently focused (selected) window always stays at 100%.
    pub window_opacity: f64,
    pub corner_radius: i32,
    /// When true, `pixdecor` does not apply rounded corners to client-side decorated windows
    /// that draw their own header bar (`pixdecor/csd_rounded_corners = false`). Off by default.
    pub skip_csd_rounded_corners: bool,
    pub shadow_radius: i32,
    pub shadow_offset_y: i32,
    /// Whether the 1px rounded window outline is enabled (`pixdecor/outline_width = 1.0` vs `0.0`).
    pub outline_enabled: bool,
    /// Window outline RGB + active opacity for Dark mode.
    pub outline_dark: RgbaColor,
    /// Window outline RGB + active opacity for Light mode.
    pub outline_light: RgbaColor,
    /// When true, custom outline color edits apply identically to both Light and Dark themes.
    pub outline_same_for_both: bool,
    /// Whether the 1px outer outline on the taskbar, launcher, widgets, and popups is enabled.
    pub shell_outline_enabled: bool,
    /// When true, Shell Outline mirrors Window Outline's toggle, color, and opacity.
    pub shell_outline_follow_window: bool,
    /// Shell outline RGB + opacity for Dark mode (`@kanso_shell_outline`).
    pub shell_outline_dark: RgbaColor,
    /// Shell outline RGB + opacity for Light mode (`@kanso_shell_outline`).
    pub shell_outline_light: RgbaColor,
    /// When true, custom shell outline color edits apply identically to both Light and Dark themes.
    pub shell_outline_same_for_both: bool,
    /// Whether the 2px inset top light bevel is enabled (`pixdecor/top_bevel_width = 2.0` vs `0.0`).
    pub bevel_enabled: bool,
    /// Window top bevel RGB + active opacity for Dark mode.
    pub bevel_dark: RgbaColor,
    /// Window top bevel RGB + active opacity for Light mode.
    pub bevel_light: RgbaColor,
    /// When true, custom bevel color edits apply identically to both Light and Dark themes.
    pub bevel_same_for_both: bool,
    pub opaque_apps: Vec<String>,
    pub translucent_apps: Vec<String>,
    pub translucent_app_alpha: f64,
}

#[derive(Debug, Default, Deserialize)]
struct AcrylicMaterialWire {
    surface_opacity: Option<f64>,
    inner_surface_opacity: Option<f64>,
    kawase_offset: Option<f64>,
    kawase_iterations: Option<i32>,
    kawase_degrade: Option<i32>,
    noise_strength: Option<f64>,
    vibrancy: Option<f64>,
    contrast: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct RgbaColorWire {
    r: Option<f64>,
    g: Option<f64>,
    b: Option<f64>,
    a: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct AcrylicConfigWire {
    mode: Option<ThemeMode>,
    accent_dark: Option<RgbaColorWire>,
    accent_light: Option<RgbaColorWire>,
    accent_same_for_both: Option<bool>,
    folder_color: Option<FolderColor>,
    material_dark: Option<AcrylicMaterialWire>,
    material_light: Option<AcrylicMaterialWire>,
    // Optional flat suffixed aliases
    surface_opacity_dark: Option<f64>,
    surface_opacity_light: Option<f64>,
    inner_surface_opacity_dark: Option<f64>,
    inner_surface_opacity_light: Option<f64>,
    kawase_offset_dark: Option<f64>,
    kawase_offset_light: Option<f64>,
    kawase_iterations_dark: Option<i32>,
    kawase_iterations_light: Option<i32>,
    kawase_degrade_dark: Option<i32>,
    kawase_degrade_light: Option<i32>,
    noise_strength_dark: Option<f64>,
    noise_strength_light: Option<f64>,
    vibrancy_dark: Option<f64>,
    vibrancy_light: Option<f64>,
    contrast_dark: Option<f64>,
    contrast_light: Option<f64>,
    // Legacy v1 shared scalar fields
    surface_opacity: Option<f64>,
    inner_surface_opacity: Option<f64>,
    kawase_offset: Option<f64>,
    kawase_iterations: Option<i32>,
    kawase_degrade: Option<i32>,
    noise_strength: Option<f64>,
    vibrancy: Option<f64>,
    contrast: Option<f64>,
    tint_color: Option<RgbaColorWire>,
    tint_alpha: Option<f64>,
    tint_dark: Option<RgbaColorWire>,
    tint_light: Option<RgbaColorWire>,
    window_opacity: Option<f64>,
    corner_radius: Option<i32>,
    skip_csd_rounded_corners: Option<bool>,
    shadow_radius: Option<i32>,
    shadow_offset_y: Option<i32>,
    outline_enabled: Option<bool>,
    outline_dark: Option<RgbaColorWire>,
    outline_light: Option<RgbaColorWire>,
    outline_same_for_both: Option<bool>,
    shell_outline_enabled: Option<bool>,
    shell_outline_follow_window: Option<bool>,
    shell_outline_dark: Option<RgbaColorWire>,
    shell_outline_light: Option<RgbaColorWire>,
    shell_outline_same_for_both: Option<bool>,
    bevel_enabled: Option<bool>,
    bevel_dark: Option<RgbaColorWire>,
    bevel_light: Option<RgbaColorWire>,
    bevel_same_for_both: Option<bool>,
    opaque_apps: Option<Vec<String>>,
    translucent_apps: Option<Vec<String>>,
    translucent_app_alpha: Option<f64>,
}

fn finite_clamped(val: Option<f64>, min: f64, max: f64) -> Option<f64> {
    val.filter(|v| v.is_finite()).map(|v| v.clamp(min, max))
}

fn resolve_rgba_wire(
    wire: Option<&RgbaColorWire>,
    fallback: RgbaColor,
    force_opaque: bool,
) -> RgbaColor {
    let Some(w) = wire else {
        return if force_opaque {
            fallback.with_alpha(1.0)
        } else {
            fallback
        };
    };
    let r = finite_clamped(w.r, 0.0, 1.0).unwrap_or(fallback.r);
    let g = finite_clamped(w.g, 0.0, 1.0).unwrap_or(fallback.g);
    let b = finite_clamped(w.b, 0.0, 1.0).unwrap_or(fallback.b);
    let a = if force_opaque {
        1.0
    } else {
        finite_clamped(w.a, 0.0, 1.0).unwrap_or(fallback.a)
    };
    RgbaColor::new(r, g, b, a)
}

impl<'de> Deserialize<'de> for AcrylicConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let w = AcrylicConfigWire::deserialize(deserializer)?;
        let mode = w.mode.unwrap_or(ThemeMode::Dark);
        let def = Self::kanso_default(mode);

        let resolve_material = |target: ThemeMode,
                                mat_wire: Option<&AcrylicMaterialWire>,
                                flat_surface: Option<f64>,
                                flat_inner: Option<f64>,
                                flat_offset: Option<f64>,
                                flat_iters: Option<i32>,
                                flat_degrade: Option<i32>,
                                flat_noise: Option<f64>,
                                flat_vibrancy: Option<f64>,
                                flat_contrast: Option<f64>| {
            let base = AcrylicMaterial::default_for(target);
            let pick_f = |nested: Option<f64>,
                          flat: Option<f64>,
                          legacy: Option<f64>,
                          min: f64,
                          max: f64,
                          default_v: f64| {
                finite_clamped(nested, min, max)
                    .or_else(|| finite_clamped(flat, min, max))
                    .or_else(|| finite_clamped(legacy, min, max))
                    .unwrap_or(default_v)
            };
            let pick_i = |nested: Option<i32>,
                          flat: Option<i32>,
                          legacy: Option<i32>,
                          min: i32,
                          max: i32,
                          default_v: i32| {
                nested
                    .or(flat)
                    .or(legacy)
                    .map(|v| v.clamp(min, max))
                    .unwrap_or(default_v)
            };
            AcrylicMaterial {
                surface_opacity: pick_f(
                    mat_wire.and_then(|m| m.surface_opacity),
                    flat_surface,
                    w.surface_opacity,
                    0.0,
                    1.0,
                    base.surface_opacity,
                ),
                inner_surface_opacity: pick_f(
                    mat_wire.and_then(|m| m.inner_surface_opacity),
                    flat_inner,
                    w.inner_surface_opacity,
                    0.0,
                    1.0,
                    base.inner_surface_opacity,
                ),
                kawase_offset: pick_f(
                    mat_wire.and_then(|m| m.kawase_offset),
                    flat_offset,
                    w.kawase_offset,
                    0.0,
                    10.0,
                    base.kawase_offset,
                ),
                kawase_iterations: pick_i(
                    mat_wire.and_then(|m| m.kawase_iterations),
                    flat_iters,
                    w.kawase_iterations,
                    0,
                    6,
                    base.kawase_iterations,
                ),
                kawase_degrade: pick_i(
                    mat_wire.and_then(|m| m.kawase_degrade),
                    flat_degrade,
                    w.kawase_degrade,
                    1,
                    6,
                    base.kawase_degrade,
                ),
                noise_strength: pick_f(
                    mat_wire.and_then(|m| m.noise_strength),
                    flat_noise,
                    w.noise_strength,
                    0.0,
                    0.2,
                    base.noise_strength,
                ),
                vibrancy: pick_f(
                    mat_wire.and_then(|m| m.vibrancy),
                    flat_vibrancy,
                    w.vibrancy,
                    -1.0,
                    2.0,
                    base.vibrancy,
                ),
                contrast: pick_f(
                    mat_wire.and_then(|m| m.contrast),
                    flat_contrast,
                    w.contrast,
                    0.5,
                    2.0,
                    base.contrast,
                ),
            }
        };

        let resolve_tint =
            |target: ThemeMode, explicit: Option<&RgbaColorWire>, default_t: RgbaColor| {
                let legacy_rgb = if target == mode {
                    w.tint_color.as_ref()
                } else {
                    None
                };
                let legacy_alpha = if target == mode { w.tint_alpha } else { None };
                let r = finite_clamped(explicit.and_then(|c| c.r), 0.0, 1.0)
                    .or_else(|| finite_clamped(legacy_rgb.and_then(|c| c.r), 0.0, 1.0))
                    .unwrap_or(default_t.r);
                let g = finite_clamped(explicit.and_then(|c| c.g), 0.0, 1.0)
                    .or_else(|| finite_clamped(legacy_rgb.and_then(|c| c.g), 0.0, 1.0))
                    .unwrap_or(default_t.g);
                let b = finite_clamped(explicit.and_then(|c| c.b), 0.0, 1.0)
                    .or_else(|| finite_clamped(legacy_rgb.and_then(|c| c.b), 0.0, 1.0))
                    .unwrap_or(default_t.b);
                let a = finite_clamped(explicit.and_then(|c| c.a), 0.0, 1.0)
                    .or_else(|| finite_clamped(legacy_alpha, 0.0, 1.0))
                    .unwrap_or(default_t.a);
                RgbaColor::new(r, g, b, a)
            };

        Ok(Self {
            mode,
            accent_dark: resolve_rgba_wire(w.accent_dark.as_ref(), def.accent_dark, true),
            accent_light: resolve_rgba_wire(w.accent_light.as_ref(), def.accent_light, true),
            accent_same_for_both: w.accent_same_for_both.unwrap_or(def.accent_same_for_both),
            material_dark: resolve_material(
                ThemeMode::Dark,
                w.material_dark.as_ref(),
                w.surface_opacity_dark,
                w.inner_surface_opacity_dark,
                w.kawase_offset_dark,
                w.kawase_iterations_dark,
                w.kawase_degrade_dark,
                w.noise_strength_dark,
                w.vibrancy_dark,
                w.contrast_dark,
            ),
            material_light: resolve_material(
                ThemeMode::Light,
                w.material_light.as_ref(),
                w.surface_opacity_light,
                w.inner_surface_opacity_light,
                w.kawase_offset_light,
                w.kawase_iterations_light,
                w.kawase_degrade_light,
                w.noise_strength_light,
                w.vibrancy_light,
                w.contrast_light,
            ),
            tint_dark: resolve_tint(ThemeMode::Dark, w.tint_dark.as_ref(), def.tint_dark),
            tint_light: resolve_tint(ThemeMode::Light, w.tint_light.as_ref(), def.tint_light),
            window_opacity: finite_clamped(w.window_opacity, 0.40, 1.00)
                .unwrap_or(def.window_opacity),
            corner_radius: w
                .corner_radius
                .map(|v| v.clamp(0, 20))
                .unwrap_or(def.corner_radius),
            skip_csd_rounded_corners: w
                .skip_csd_rounded_corners
                .unwrap_or(def.skip_csd_rounded_corners),
            shadow_radius: w
                .shadow_radius
                .map(|v| v.clamp(0, 40))
                .unwrap_or(def.shadow_radius),
            shadow_offset_y: w
                .shadow_offset_y
                .map(|v| v.clamp(-100, 100))
                .unwrap_or(def.shadow_offset_y),
            outline_enabled: w.outline_enabled.unwrap_or(def.outline_enabled),
            outline_dark: resolve_rgba_wire(w.outline_dark.as_ref(), def.outline_dark, false),
            outline_light: resolve_rgba_wire(w.outline_light.as_ref(), def.outline_light, false),
            outline_same_for_both: w.outline_same_for_both.unwrap_or(def.outline_same_for_both),
            shell_outline_enabled: w.shell_outline_enabled.unwrap_or(def.shell_outline_enabled),
            shell_outline_follow_window: w
                .shell_outline_follow_window
                .unwrap_or(def.shell_outline_follow_window),
            shell_outline_dark: resolve_rgba_wire(
                w.shell_outline_dark.as_ref(),
                def.shell_outline_dark,
                false,
            ),
            shell_outline_light: resolve_rgba_wire(
                w.shell_outline_light.as_ref(),
                def.shell_outline_light,
                false,
            ),
            shell_outline_same_for_both: w
                .shell_outline_same_for_both
                .unwrap_or(def.shell_outline_same_for_both),
            bevel_enabled: w.bevel_enabled.unwrap_or(def.bevel_enabled),
            bevel_dark: resolve_rgba_wire(w.bevel_dark.as_ref(), def.bevel_dark, false),
            bevel_light: resolve_rgba_wire(w.bevel_light.as_ref(), def.bevel_light, false),
            bevel_same_for_both: w.bevel_same_for_both.unwrap_or(def.bevel_same_for_both),
            opaque_apps: w.opaque_apps.unwrap_or(def.opaque_apps),
            translucent_apps: w.translucent_apps.unwrap_or(def.translucent_apps),
            translucent_app_alpha: finite_clamped(w.translucent_app_alpha, 0.40, 1.00)
                .unwrap_or(def.translucent_app_alpha),
            folder_color: w.folder_color.unwrap_or(def.folder_color),
        })
    }
}

impl AcrylicConfig {
    pub fn kanso_default(mode: ThemeMode) -> Self {
        Self {
            mode,
            accent_dark: DEFAULT_ACCENT_DARK,
            accent_light: DEFAULT_ACCENT_LIGHT,
            accent_same_for_both: false,
            folder_color: FolderColor::Gray,
            material_dark: DEFAULT_MATERIAL_DARK,
            material_light: DEFAULT_MATERIAL_LIGHT,
            tint_dark: DEFAULT_TINT_DARK,
            tint_light: DEFAULT_TINT_LIGHT,
            window_opacity: 1.00,
            corner_radius: 20,
            skip_csd_rounded_corners: false,
            shadow_radius: 12,
            shadow_offset_y: 72,
            outline_enabled: true,
            outline_dark: DEFAULT_OUTLINE_DARK,
            outline_light: DEFAULT_OUTLINE_LIGHT,
            outline_same_for_both: false,
            shell_outline_enabled: true,
            shell_outline_follow_window: true,
            shell_outline_dark: DEFAULT_SHELL_OUTLINE_DARK,
            shell_outline_light: DEFAULT_SHELL_OUTLINE_LIGHT,
            shell_outline_same_for_both: false,
            bevel_enabled: true,
            bevel_dark: DEFAULT_BEVEL_DARK,
            bevel_light: DEFAULT_BEVEL_LIGHT,
            bevel_same_for_both: false,
            opaque_apps: vec!["mpv".into(), "imv".into(), "firefox".into()],
            translucent_apps: vec![
                "code".into(),
                "code-oss".into(),
                "discord".into(),
                "obsidian".into(),
            ],
            translucent_app_alpha: 0.90,
        }
    }

    pub fn material(&self, mode: ThemeMode) -> &AcrylicMaterial {
        match mode {
            ThemeMode::Dark => &self.material_dark,
            ThemeMode::Light => &self.material_light,
        }
    }

    pub fn material_mut(&mut self, mode: ThemeMode) -> &mut AcrylicMaterial {
        match mode {
            ThemeMode::Dark => &mut self.material_dark,
            ThemeMode::Light => &mut self.material_light,
        }
    }

    pub fn active_material(&self) -> &AcrylicMaterial {
        self.material(self.mode)
    }

    pub fn active_material_mut(&mut self) -> &mut AcrylicMaterial {
        self.material_mut(self.mode)
    }

    pub fn tint_for(&self, mode: ThemeMode) -> RgbaColor {
        match mode {
            ThemeMode::Dark => self.tint_dark,
            ThemeMode::Light => self.tint_light,
        }
    }

    /// Resets only the active mode's material, tint, accent, and chrome defaults while
    /// leaving the inactive mode's customizations intact.
    pub fn reset_active_mode_to_default(&mut self) {
        let def = Self::kanso_default(self.mode);
        match self.mode {
            ThemeMode::Dark => {
                self.material_dark = def.material_dark;
                self.tint_dark = def.tint_dark;
                self.accent_dark = def.accent_dark;
                self.outline_dark = def.outline_dark;
                self.shell_outline_dark = def.shell_outline_dark;
                self.bevel_dark = def.bevel_dark;
            }
            ThemeMode::Light => {
                self.material_light = def.material_light;
                self.tint_light = def.tint_light;
                self.accent_light = def.accent_light;
                self.outline_light = def.outline_light;
                self.shell_outline_light = def.shell_outline_light;
                self.bevel_light = def.bevel_light;
            }
        }
        self.accent_same_for_both = false;
        self.outline_same_for_both = false;
        self.shell_outline_same_for_both = false;
        self.bevel_same_for_both = false;
        self.window_opacity = def.window_opacity;
        self.corner_radius = def.corner_radius;
        self.skip_csd_rounded_corners = def.skip_csd_rounded_corners;
        self.shadow_radius = def.shadow_radius;
        self.shadow_offset_y = def.shadow_offset_y;
        self.outline_enabled = def.outline_enabled;
        self.shell_outline_enabled = def.shell_outline_enabled;
        self.shell_outline_follow_window = def.shell_outline_follow_window;
        self.bevel_enabled = def.bevel_enabled;
        self.opaque_apps = def.opaque_apps;
        self.translucent_apps = def.translucent_apps;
        self.translucent_app_alpha = def.translucent_app_alpha;
    }

    pub fn active_outline(&self) -> RgbaColor {
        match self.mode {
            ThemeMode::Dark => self.outline_dark,
            ThemeMode::Light => self.outline_light,
        }
    }

    pub fn set_active_outline_color(&mut self, color: RgbaColor) {
        if self.outline_same_for_both {
            self.outline_dark = color.with_alpha(self.outline_dark.a.clamp(0.0, 1.0));
            self.outline_light = color.with_alpha(self.outline_light.a.clamp(0.0, 1.0));
        } else {
            match self.mode {
                ThemeMode::Dark => {
                    self.outline_dark = color.with_alpha(self.outline_dark.a.clamp(0.0, 1.0));
                }
                ThemeMode::Light => {
                    self.outline_light = color.with_alpha(self.outline_light.a.clamp(0.0, 1.0));
                }
            }
        }
    }

    pub fn set_active_outline_opacity(&mut self, alpha: f64) {
        let a = alpha.clamp(0.0, 1.0);
        match self.mode {
            ThemeMode::Dark => self.outline_dark.a = a,
            ThemeMode::Light => self.outline_light.a = a,
        }
    }

    pub fn set_outline_same_for_both(&mut self, same: bool) {
        self.outline_same_for_both = same;
        if same {
            let cur = self.active_outline();
            self.outline_dark = cur.with_alpha(self.outline_dark.a.clamp(0.0, 1.0));
            self.outline_light = cur.with_alpha(self.outline_light.a.clamp(0.0, 1.0));
        }
    }

    pub fn active_shell_outline(&self) -> RgbaColor {
        match self.mode {
            ThemeMode::Dark => self.shell_outline_dark,
            ThemeMode::Light => self.shell_outline_light,
        }
    }

    pub fn effective_shell_outline_enabled(&self) -> bool {
        if self.shell_outline_follow_window {
            self.outline_enabled
        } else {
            self.shell_outline_enabled
        }
    }

    pub fn effective_shell_outline_display(&self) -> RgbaColor {
        if self.shell_outline_follow_window {
            self.active_outline()
        } else {
            self.active_shell_outline()
        }
    }

    pub fn effective_shell_outline_for_mode(&self, mode: ThemeMode) -> RgbaColor {
        if self.shell_outline_follow_window {
            let base = match mode {
                ThemeMode::Dark => self.outline_dark,
                ThemeMode::Light => self.outline_light,
            };
            if self.outline_enabled {
                base
            } else {
                base.with_alpha(0.0)
            }
        } else {
            let base = match mode {
                ThemeMode::Dark => self.shell_outline_dark,
                ThemeMode::Light => self.shell_outline_light,
            };
            if self.shell_outline_enabled {
                base
            } else {
                base.with_alpha(0.0)
            }
        }
    }

    pub fn set_active_shell_outline_color(&mut self, color: RgbaColor) {
        if self.shell_outline_same_for_both {
            self.shell_outline_dark = color.with_alpha(self.shell_outline_dark.a.clamp(0.0, 1.0));
            self.shell_outline_light = color.with_alpha(self.shell_outline_light.a.clamp(0.0, 1.0));
        } else {
            match self.mode {
                ThemeMode::Dark => {
                    self.shell_outline_dark =
                        color.with_alpha(self.shell_outline_dark.a.clamp(0.0, 1.0));
                }
                ThemeMode::Light => {
                    self.shell_outline_light =
                        color.with_alpha(self.shell_outline_light.a.clamp(0.0, 1.0));
                }
            }
        }
    }

    pub fn set_active_shell_outline_opacity(&mut self, alpha: f64) {
        let a = alpha.clamp(0.0, 1.0);
        match self.mode {
            ThemeMode::Dark => self.shell_outline_dark.a = a,
            ThemeMode::Light => self.shell_outline_light.a = a,
        }
    }

    pub fn set_shell_outline_same_for_both(&mut self, same: bool) {
        self.shell_outline_same_for_both = same;
        if same {
            let cur = self.active_shell_outline();
            self.shell_outline_dark = cur.with_alpha(self.shell_outline_dark.a.clamp(0.0, 1.0));
            self.shell_outline_light = cur.with_alpha(self.shell_outline_light.a.clamp(0.0, 1.0));
        }
    }

    pub fn active_bevel(&self) -> RgbaColor {
        match self.mode {
            ThemeMode::Dark => self.bevel_dark,
            ThemeMode::Light => self.bevel_light,
        }
    }

    pub fn set_active_bevel_color(&mut self, color: RgbaColor) {
        if self.bevel_same_for_both {
            self.bevel_dark = color.with_alpha(self.bevel_dark.a.clamp(0.0, 1.0));
            self.bevel_light = color.with_alpha(self.bevel_light.a.clamp(0.0, 1.0));
        } else {
            match self.mode {
                ThemeMode::Dark => {
                    self.bevel_dark = color.with_alpha(self.bevel_dark.a.clamp(0.0, 1.0));
                }
                ThemeMode::Light => {
                    self.bevel_light = color.with_alpha(self.bevel_light.a.clamp(0.0, 1.0));
                }
            }
        }
    }

    pub fn set_active_bevel_opacity(&mut self, alpha: f64) {
        let a = alpha.clamp(0.0, 1.0);
        match self.mode {
            ThemeMode::Dark => self.bevel_dark.a = a,
            ThemeMode::Light => self.bevel_light.a = a,
        }
    }

    pub fn set_bevel_same_for_both(&mut self, same: bool) {
        self.bevel_same_for_both = same;
        if same {
            let cur = self.active_bevel();
            self.bevel_dark = cur.with_alpha(self.bevel_dark.a.clamp(0.0, 1.0));
            self.bevel_light = cur.with_alpha(self.bevel_light.a.clamp(0.0, 1.0));
        }
    }

    pub fn active_accent(&self) -> RgbaColor {
        match self.mode {
            ThemeMode::Dark => self.accent_dark,
            ThemeMode::Light => self.accent_light,
        }
    }

    pub fn set_active_accent(&mut self, color: RgbaColor) {
        let c = color.with_alpha(1.0);
        if self.accent_same_for_both {
            self.accent_dark = c;
            self.accent_light = c;
        } else {
            match self.mode {
                ThemeMode::Dark => self.accent_dark = c,
                ThemeMode::Light => self.accent_light = c,
            }
        }
    }

    pub fn apply_accent_preset(&mut self, preset: AccentPreset) {
        self.accent_dark = preset.dark_color();
        self.accent_light = preset.light_color();
        self.accent_same_for_both = false;
    }

    pub fn set_accent_same_for_both(&mut self, same: bool) {
        self.accent_same_for_both = same;
        if same {
            let cur = self.active_accent().with_alpha(1.0);
            self.accent_dark = cur;
            self.accent_light = cur;
        }
    }

    /// Returns the built-in preset active for the current theme, or `None` when a custom color
    /// (including a synced custom color shared across both themes) is active.
    pub fn active_accent_preset(&self) -> Option<AccentPreset> {
        if self.accent_same_for_both {
            return None;
        }
        AccentPreset::from_color_for_mode(self.mode, self.active_accent())
    }

    pub fn active_tint(&self) -> RgbaColor {
        self.tint_for(self.mode)
    }

    pub fn set_active_tint_color(&mut self, color: RgbaColor) {
        let target = match self.mode {
            ThemeMode::Dark => &mut self.tint_dark,
            ThemeMode::Light => &mut self.tint_light,
        };
        *target = color.with_alpha(target.a.clamp(0.0, 1.0));
    }

    pub fn set_active_tint_alpha(&mut self, alpha: f64) {
        let a = alpha.clamp(0.0, 1.0);
        match self.mode {
            ThemeMode::Dark => self.tint_dark.a = a,
            ThemeMode::Light => self.tint_light.a = a,
        }
    }

    pub fn apply_preset(&mut self, preset: AcrylicPreset) {
        let mode = self.mode;
        let def_mat = AcrylicMaterial::default_for(mode);
        let def_tint = match mode {
            ThemeMode::Dark => DEFAULT_TINT_DARK,
            ThemeMode::Light => DEFAULT_TINT_LIGHT,
        };
        match preset {
            AcrylicPreset::Subtle => {
                match mode {
                    ThemeMode::Dark => {
                        self.material_dark = AcrylicMaterial {
                            surface_opacity: 0.84,
                            inner_surface_opacity: 0.35,
                            kawase_offset: 1.40,
                            kawase_iterations: 2,
                            kawase_degrade: 2,
                            noise_strength: 0.012,
                            vibrancy: 0.12,
                            contrast: 1.00,
                        };
                        self.tint_dark = def_tint.with_alpha(0.00);
                    }
                    ThemeMode::Light => {
                        self.material_light = AcrylicMaterial {
                            surface_opacity: 0.90,
                            inner_surface_opacity: 0.55,
                            kawase_offset: 1.40,
                            kawase_iterations: 2,
                            kawase_degrade: 2,
                            noise_strength: 0.012,
                            vibrancy: 0.06,
                            contrast: 0.98,
                        };
                        self.tint_light = def_tint.with_alpha(0.04);
                    }
                }
                self.window_opacity = 1.00;
                self.translucent_app_alpha = 0.94;
            }
            AcrylicPreset::Standard => {
                *self.material_mut(mode) = def_mat;
                match mode {
                    ThemeMode::Dark => self.tint_dark = def_tint,
                    ThemeMode::Light => self.tint_light = def_tint,
                }
                self.window_opacity = 1.00;
                self.translucent_app_alpha = 0.90;
            }
            AcrylicPreset::Performance => {
                *self.material_mut(mode) = AcrylicMaterial {
                    surface_opacity: 1.00,
                    inner_surface_opacity: 1.00,
                    kawase_offset: 0.0,
                    kawase_iterations: 0,
                    kawase_degrade: 3,
                    noise_strength: 0.0,
                    vibrancy: 0.0,
                    contrast: 1.00,
                };
                match mode {
                    ThemeMode::Dark => self.tint_dark = def_tint.with_alpha(0.0),
                    ThemeMode::Light => self.tint_light = def_tint.with_alpha(0.0),
                }
                self.window_opacity = 1.00;
                self.translucent_app_alpha = 1.00;
            }
        }
    }

    /// Detects whether the active mode's Acrylic/opacity values match one of the built-in presets.
    pub fn detect_preset(&self) -> Option<AcrylicPreset> {
        let eq = |a: f64, b: f64| (a - b).abs() < 0.015;
        let cur = self.active_material();
        let cur_tint = self.active_tint();
        for preset in AcrylicPreset::ALL {
            let mut probe = self.clone();
            probe.apply_preset(preset);
            let target = probe.active_material();
            let target_tint = probe.active_tint();
            if eq(cur.kawase_offset, target.kawase_offset)
                && cur.kawase_iterations == target.kawase_iterations
                && cur.kawase_degrade == target.kawase_degrade
                && (cur.noise_strength - target.noise_strength).abs() < 0.0025
                && eq(cur.vibrancy, target.vibrancy)
                && eq(cur.contrast, target.contrast)
                && eq(cur_tint.a, target_tint.a)
                && eq(self.window_opacity, probe.window_opacity)
                && eq(cur.surface_opacity, target.surface_opacity)
                && eq(cur.inner_surface_opacity, target.inner_surface_opacity)
            {
                return Some(preset);
            }
        }
        None
    }
}

struct PixdecorNeutralPalette {
    fg: RgbaColor,
    bg: RgbaColor,
    fg_text: RgbaColor,
    bg_text: RgbaColor,
    button: RgbaColor,
    shadow: RgbaColor,
    inactive_shadow: RgbaColor,
}

fn neutral_pixdecor_palette(mode: ThemeMode) -> PixdecorNeutralPalette {
    match mode {
        ThemeMode::Dark => PixdecorNeutralPalette {
            // Exact straight-alpha body color matching @kanso_bg (rgba(22, 22, 22, bg_alpha))
            fg: RgbaColor::from_rgb_u8(22, 22, 22),
            bg: RgbaColor::from_rgb_u8(22, 22, 22),
            fg_text: RgbaColor::new(0.950, 0.950, 0.950, 0.600),
            bg_text: RgbaColor::new(0.640, 0.640, 0.640, 0.600),
            button: RgbaColor::new(0.950, 0.950, 0.950, 0.90),
            shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.480),
            inactive_shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.280),
        },
        ThemeMode::Light => PixdecorNeutralPalette {
            // Exact straight-alpha body color matching @kanso_bg (rgba(246, 246, 246, bg_alpha))
            fg: RgbaColor::from_rgb_u8(246, 246, 246),
            bg: RgbaColor::from_rgb_u8(246, 246, 246),
            fg_text: RgbaColor::new(0.094, 0.094, 0.094, 0.920),
            bg_text: RgbaColor::new(0.282, 0.282, 0.282, 0.800),
            button: RgbaColor::new(0.094, 0.094, 0.094, 0.920),
            shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.260),
            inactive_shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.150),
        },
    }
}

pub fn read_theme_mode(paths: &KansoPaths) -> ThemeMode {
    fs::read_to_string(paths.theme_state())
        .ok()
        .and_then(|s| ThemeMode::parse(&s))
        .unwrap_or(ThemeMode::Dark)
}

/// Reads the currently configured wallpaper path from `hyprlock.conf`, falling back to the mode default.
pub fn read_current_wallpaper(paths: &KansoPaths) -> PathBuf {
    if let Ok(text) = fs::read_to_string(paths.hyprlock_conf()) {
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("path") {
                if let Some((_, val)) = rest.split_once('=') {
                    let candidate = PathBuf::from(val.trim());
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
    }
    let mode = read_theme_mode(paths);
    paths.default_wallpaper(mode == ThemeMode::Dark)
}

/// Derives the unified shell/popup corner radius (`0..=10px`) from the global
/// window corner radius (`0..=20px`) using proportional half-scaling (`round(R / 2)`):
/// `20 -> 10`, `16 -> 8`, `12 -> 6`, `8 -> 4`, `0 -> 0`.
pub fn derive_shell_radius(window_radius: i32) -> i32 {
    let r = window_radius.clamp(0, 20);
    (r + 1) / 2
}

/// Renders `~/.config/kanso/geometry.css` from the canonical window corner radius (`0..=20px`).
///
/// Loaded after `extruded.css`, `gtk-{3.0,4.0}.css`, and app static CSS so all Kanso shell
/// surfaces, GTK3/GTK4 popovers & menus, floating taskbar, and standalone flyouts track the
/// 2-tier radius model (`Full = R`, `Shell = round(R / 2)`) live without rewriting `sfwbar.config`.
pub fn render_geometry_css(window_radius: i32) -> String {
    let r = window_radius.clamp(0, 20);
    let s = derive_shell_radius(r);
    let bar_inner_r = (s - 1).max(0);
    let preview_close_r = (s - 2).max(0);
    let menu_item_r = (s - 4).max(0);
    let share_close_tr = (r - 1).max(0);
    let share_close_bl = s;

    format!(
        "/* Generated by kanso-settings — do not edit manually (window_radius={r}px, shell_radius={s}px) */\n\
\n\
/* Unified extruded shell surfaces (docked, compact, and floating all use shell_radius) */\n\
.kanso-extruded,\n\
.kanso-extruded-bevel,\n\
.kanso-extruded.floating,\n\
.kanso-extruded-bevel.floating {{\n\
    border-radius: {s}px;\n\
}}\n\
\n\
.kanso-extruded.seam-bottom,\n\
.kanso-extruded.compact.seam-bottom,\n\
.kanso-extruded-bevel.seam-bottom {{\n\
    border-radius: {s}px {s}px 0px 0px;\n\
}}\n\
\n\
.kanso-extruded.seam-top,\n\
.kanso-extruded.compact.seam-top,\n\
.kanso-extruded-bevel.seam-top {{\n\
    border-radius: 0px 0px {s}px {s}px;\n\
}}\n\
\n\
.kanso-extruded.seam-left,\n\
.kanso-extruded.compact.seam-left,\n\
.kanso-extruded-bevel.seam-left {{\n\
    border-radius: 0px {s}px {s}px 0px;\n\
}}\n\
\n\
.kanso-extruded.seam-right,\n\
.kanso-extruded.compact.seam-right,\n\
.kanso-extruded-bevel.seam-right {{\n\
    border-radius: {s}px 0px 0px {s}px;\n\
}}\n\
\n\
/* Screen-edge flush masks must follow seam rules so flush corners stay square */\n\
.kanso-extruded.flush-left,\n\
.kanso-extruded-bevel.flush-left {{\n\
    border-top-left-radius: 0px;\n\
    border-bottom-left-radius: 0px;\n\
}}\n\
\n\
.kanso-extruded.flush-right,\n\
.kanso-extruded-bevel.flush-right {{\n\
    border-top-right-radius: 0px;\n\
    border-bottom-right-radius: 0px;\n\
}}\n\
\n\
.kanso-extruded.flush-top,\n\
.kanso-extruded-bevel.flush-top {{\n\
    border-top-left-radius: 0px;\n\
    border-top-right-radius: 0px;\n\
}}\n\
\n\
.kanso-extruded.flush-bottom,\n\
.kanso-extruded-bevel.flush-bottom {{\n\
    border-bottom-left-radius: 0px;\n\
    border-bottom-right-radius: 0px;\n\
}}\n\
\n\
/* GTK3/GTK4 popovers, context menus, tooltips, and Kanso dropdowns */\n\
window.popup:not(.kanso-extruded-shell) decoration,\n\
menu:not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
.menu:not(popover):not(window):not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
.context-menu:not(popover):not(window):not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
.csd menu:not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
.csd .menu:not(popover):not(window):not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
.csd .context-menu:not(popover):not(window):not(.ku-popup):not(.float-sample):not(.kanso-extruded),\n\
popover.background,\n\
.csd popover.background,\n\
menu,\n\
.context-menu,\n\
.csd menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),\n\
.csd .menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),\n\
.csd .context-menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),\n\
popover > contents,\n\
tooltip,\n\
popover.kanso-font-popover,\n\
menu.kanso-dropdown-menu,\n\
.kanso-dropdown-surface,\n\
menu.kanso-power-menu,\n\
menu.kanso-context-menu {{\n\
    border-radius: {s}px;\n\
}}\n\
\n\
popover.menu modelbutton,\n\
menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,\n\
.menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,\n\
.context-menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem {{\n\
    border-radius: {menu_item_r}px;\n\
}}\n\
\n\
/* sfwbar floating taskbar & non-extruded popup fallbacks */\n\
window.kanso-floating-bar {{\n\
    border-radius: {s}px;\n\
}}\n\
\n\
window.kanso-floating-bar.kanso-floating-h button#showdesktop {{\n\
    border-radius: 0px {bar_inner_r}px {bar_inner_r}px 0px;\n\
}}\n\
\n\
window.kanso-floating-bar.kanso-floating-v button#showdesktop {{\n\
    border-radius: 0px 0px {bar_inner_r}px {bar_inner_r}px;\n\
}}\n\
\n\
grid#cal_popup_grid:not(.kanso-extruded),\n\
box#taskbar_preview_box:not(.kanso-extruded),\n\
box#taskbar_overflow_box:not(.kanso-extruded),\n\
grid#taskbar_group,\n\
box#bar_tooltip:not(.kanso-extruded),\n\
menu#taskbar_menu:not(.kanso-extruded) {{\n\
    border-radius: {s}px;\n\
}}\n\
\n\
button#taskbar_preview_close {{\n\
    border-radius: 0px {preview_close_r}px 0px 0px;\n\
}}\n\
\n\
/* Native standalone shell frames (shell tier vs full window-radius tier) */\n\
.kanso-wmenu-frame:not(.kanso-extruded),\n\
.kanso-wmenu-frame.floating,\n\
.kanso-notif-toast-card,\n\
.kanso-notif-tooltip {{\n\
    border-radius: {s}px;\n\
}}\n\
\n\
.kanso-switcher-frame,\n\
.kanso-vswitcher-frame,\n\
.kanso-share-frame {{\n\
    border-radius: {r}px;\n\
}}\n\
\n\
button.kanso-share-close-btn {{\n\
    border-radius: 0px {share_close_tr}px 0px {share_close_bl}px;\n\
}}\n"
    )
}

fn parse_ini_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_finite_f64(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn approx_eq(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() <= eps
}

fn rgba_matches_rgb_and_alpha(a: RgbaColor, b: RgbaColor, alpha_eps: f64) -> bool {
    a.to_rgb_u8() == b.to_rgb_u8() && approx_eq(a.a, b.a, alpha_eps)
}

/// Loads current Acrylic & `pixdecor` values using canonical v2 `appearance.ini` precedence,
/// with value-guarded migration from legacy v1 `wayfire.ini`, v1 `appearance.ini`, and `tokens-*.css`.
pub fn load_acrylic_config(paths: &KansoPaths) -> AcrylicConfig {
    let mode = read_theme_mode(paths);
    let mut cfg = AcrylicConfig::kanso_default(mode);
    let wf_text = fs::read_to_string(paths.wayfire_ini()).ok();
    let app_ini = fs::read_to_string(paths.appearance_ini()).ok();
    let dark_css = fs::read_to_string(paths.tokens_dark_css()).ok();
    let light_css = fs::read_to_string(paths.tokens_light_css()).ok();

    let is_v2 = app_ini.as_deref().is_some_and(|ini| {
        get_key(ini, "meta", "version")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .is_some_and(|v| v >= 2)
            || get_key(ini, "material", "dark_surface_opacity").is_some()
            || get_key(ini, "material", "light_surface_opacity").is_some()
    });

    // 1. Seed non-material shared fields from wayfire.ini (and legacy v1 active fields when not v2).
    if let Some(wf_text) = wf_text.as_deref() {
        if let Some(v) = get_key(wf_text, "pixdecor", "rounded_corner_radius")
            .and_then(|s| s.parse::<i32>().ok())
        {
            cfg.corner_radius = v.clamp(0, 20);
        }
        if let Some(b) =
            get_key(wf_text, "pixdecor", "csd_rounded_corners").and_then(|s| parse_ini_bool(&s))
        {
            cfg.skip_csd_rounded_corners = !b;
        }
        if let Some(v) =
            get_key(wf_text, "pixdecor", "shadow_radius").and_then(|s| s.parse::<i32>().ok())
        {
            cfg.shadow_radius = v.clamp(0, 40);
        }
        if let Some(v) =
            get_key(wf_text, "pixdecor", "shadow_offset_y").and_then(|s| s.parse::<i32>().ok())
        {
            cfg.shadow_offset_y = v.clamp(-100, 100);
        }
        if let Some(v) =
            get_key(wf_text, "pixdecor", "outline_width").and_then(|s| parse_finite_f64(&s))
        {
            cfg.outline_enabled = v > 0.001;
        }
        if let Some(v) =
            get_key(wf_text, "pixdecor", "top_bevel_width").and_then(|s| parse_finite_f64(&s))
        {
            cfg.bevel_enabled = v > 0.001;
        }
        if let Some(rule) = get_key(wf_text, "window-rules", "rule_kanso_window_opacity") {
            if let Some(alpha) = parse_rule_alpha(&rule) {
                cfg.window_opacity = alpha.clamp(0.40, 1.00);
            }
        }
        if let Some(expr) = get_key(wf_text, "blur", "opaque_views") {
            let trimmed = expr.trim();
            if trimmed.eq_ignore_ascii_case("none") || trimmed.is_empty() {
                cfg.opaque_apps.clear();
            } else {
                cfg.opaque_apps = parse_rule_app_ids(trimmed);
            }
        } else if let Some(rule) = get_key(wf_text, "window-rules", "rule_media_opaque") {
            let parsed = parse_rule_app_ids(&rule);
            if !parsed.is_empty() {
                cfg.opaque_apps = parsed;
            }
        }
        if let Some(rule) = get_key(wf_text, "window-rules", "rule_electron_acrylic") {
            let parsed = parse_rule_app_ids(&rule);
            if !parsed.is_empty() {
                cfg.translucent_apps = parsed;
            }
            if let Some(alpha) = parse_rule_alpha(&rule) {
                cfg.translucent_app_alpha = alpha.clamp(0.40, 1.00);
            }
        }

        if !is_v2 {
            // Legacy v1 home migration from wayfire.ini [blur] and [pixdecor]:
            // Stock v1 or current active-mode blur values leave each mode at its v2 default;
            // customized v1 shared blur values migrate to both modes so existing user tuning is preserved.
            let active_def = AcrylicMaterial::default_for(mode);
            if let Some(v) =
                get_key(wf_text, "blur", "kawase_offset").and_then(|s| parse_finite_f64(&s))
            {
                let v = v.clamp(0.0, 10.0);
                if !approx_eq(v, LEGACY_V1_KAWASE_OFFSET, 0.005)
                    && !approx_eq(v, active_def.kawase_offset, 0.005)
                {
                    cfg.material_dark.kawase_offset = v;
                    cfg.material_light.kawase_offset = v;
                }
            }
            if let Some(v) = get_key(wf_text, "blur", "kawase_iterations")
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                let v = v.clamp(0, 6);
                if v != LEGACY_V1_KAWASE_ITERATIONS && v != active_def.kawase_iterations {
                    cfg.material_dark.kawase_iterations = v;
                    cfg.material_light.kawase_iterations = v;
                }
            }
            if let Some(v) = get_key(wf_text, "blur", "kawase_degrade")
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                let v = v.clamp(1, 6);
                if v != LEGACY_V1_KAWASE_DEGRADE && v != active_def.kawase_degrade {
                    cfg.material_dark.kawase_degrade = v;
                    cfg.material_light.kawase_degrade = v;
                }
            }
            if let Some(v) =
                get_key(wf_text, "blur", "noise_strength").and_then(|s| parse_finite_f64(&s))
            {
                let v = v.clamp(0.0, 0.2);
                if !approx_eq(v, LEGACY_V1_NOISE_STRENGTH, 0.0005) {
                    cfg.material_dark.noise_strength = v;
                    cfg.material_light.noise_strength = v;
                }
            }
            if let Some(v) = get_key(wf_text, "blur", "vibrancy").and_then(|s| parse_finite_f64(&s))
            {
                let v = v.clamp(-1.0, 2.0);
                if !approx_eq(v, LEGACY_V1_VIBRANCY, 0.005) {
                    cfg.material_dark.vibrancy = v;
                    cfg.material_light.vibrancy = v;
                }
            }
            if let Some(v) = get_key(wf_text, "blur", "contrast").and_then(|s| parse_finite_f64(&s))
            {
                let v = v.clamp(0.5, 2.0);
                if !approx_eq(v, LEGACY_V1_CONTRAST, 0.005) {
                    cfg.material_dark.contrast = v;
                    cfg.material_light.contrast = v;
                }
            }
            let wf_tint_rgb = get_key(wf_text, "blur", "tint_color")
                .and_then(|s| RgbaColor::from_wayfire_str(&s));
            let wf_tint_a =
                get_key(wf_text, "blur", "tint_alpha").and_then(|s| parse_finite_f64(&s));
            if wf_tint_rgb.is_some() || wf_tint_a.is_some() {
                let default_legacy_tint = match mode {
                    ThemeMode::Dark => DEFAULT_TINT_DARK,
                    ThemeMode::Light => LEGACY_V1_TINT_LIGHT,
                };
                let candidate = wf_tint_rgb
                    .unwrap_or(default_legacy_tint)
                    .with_alpha(wf_tint_a.unwrap_or(default_legacy_tint.a).clamp(0.0, 1.0));
                let is_old_light_stock = mode == ThemeMode::Light
                    && rgba_matches_rgb_and_alpha(candidate, LEGACY_V1_TINT_LIGHT, 0.005);
                if !is_old_light_stock {
                    match mode {
                        ThemeMode::Dark => cfg.tint_dark = candidate,
                        ThemeMode::Light => cfg.tint_light = candidate,
                    }
                }
            }
            if let Some(c) = get_key(wf_text, "pixdecor", "outline_color")
                .and_then(|s| RgbaColor::from_wayfire_str(&s))
            {
                let is_old_light_stock = mode == ThemeMode::Light
                    && rgba_matches_rgb_and_alpha(c, LEGACY_V1_OUTLINE_LIGHT, 0.005);
                if !is_old_light_stock {
                    match mode {
                        ThemeMode::Dark => cfg.outline_dark = c,
                        ThemeMode::Light => cfg.outline_light = c,
                    }
                }
            }
            if let Some(c) = get_key(wf_text, "pixdecor", "top_bevel_color")
                .and_then(|s| RgbaColor::from_wayfire_str(&s))
            {
                let is_old_light_stock = mode == ThemeMode::Light
                    && rgba_matches_rgb_and_alpha(c, LEGACY_V1_BEVEL_LIGHT, 0.005);
                if !is_old_light_stock {
                    match mode {
                        ThemeMode::Dark => cfg.bevel_dark = c,
                        ThemeMode::Light => cfg.bevel_light = c,
                    }
                }
            }
        }
    }

    // 2. Seed per-mode accents (and legacy v1 per-mode surface opacities when not v2) from token files.
    //    Canonical appearance.ini v2 values applied in step 3 ALWAYS override these seeds.
    if let Some(css) = dark_css.as_deref() {
        if let Some(accent) = read_token_color(css, "kanso_accent") {
            cfg.accent_dark = accent.with_alpha(1.0);
        }
        if !is_v2 {
            if let Some(alpha) = read_token_alpha(css, "kanso_bg") {
                cfg.material_dark.surface_opacity = alpha.clamp(0.00, 1.00);
            }
            if let Some(inner) = read_token_alpha(css, "kanso_bg_elevated") {
                cfg.material_dark.inner_surface_opacity = inner.clamp(0.00, 1.00);
            }
        }
    }
    if let Some(css) = light_css.as_deref() {
        if let Some(accent) = read_token_color(css, "kanso_accent") {
            cfg.accent_light = accent.with_alpha(1.0);
        }
        if !is_v2 {
            if let Some(alpha) = read_token_alpha(css, "kanso_bg") {
                let clamped = alpha.clamp(0.00, 1.00);
                // Upgrade unmodified v1 Light default (0.50) to v2 Light baseline (0.82); keep custom values.
                if !approx_eq(clamped, LEGACY_V1_SURFACE_OPACITY, 0.005) {
                    cfg.material_light.surface_opacity = clamped;
                }
            }
            if let Some(inner) = read_token_alpha(css, "kanso_bg_elevated") {
                let clamped = inner.clamp(0.00, 1.00);
                // Upgrade unmodified v1 Light default (0.35) to v2 Light baseline (0.55); keep custom values.
                if !approx_eq(clamped, LEGACY_V1_INNER_OPACITY, 0.005) {
                    cfg.material_light.inner_surface_opacity = clamped;
                }
            }
        }
    }

    // 3. Apply canonical persisted preferences from appearance.ini (v2 always wins).
    if let Some(app_ini) = app_ini.as_deref() {
        if let Some(v) =
            get_key(app_ini, "geometry", "corner_radius").and_then(|s| s.parse::<i32>().ok())
        {
            cfg.corner_radius = v.clamp(0, 20);
        }
        if let Some(b) = get_key(app_ini, "geometry", "skip_csd_rounded_corners")
            .and_then(|s| parse_ini_bool(&s))
        {
            cfg.skip_csd_rounded_corners = b;
        }
        if let Some(v) = get_key(app_ini, "opacity", "unfocused_window_opacity")
            .and_then(|s| parse_finite_f64(&s))
        {
            cfg.window_opacity = v.clamp(0.40, 1.00);
        }

        // Canonical v2 [material] keys (independent Dark & Light material profiles).
        if let Some(v) =
            get_key(app_ini, "material", "dark_surface_opacity").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.surface_opacity = v.clamp(0.00, 1.00);
        }
        if let Some(v) =
            get_key(app_ini, "material", "light_surface_opacity").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.surface_opacity = v.clamp(0.00, 1.00);
        }
        if let Some(v) = get_key(app_ini, "material", "dark_inner_surface_opacity")
            .and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.inner_surface_opacity = v.clamp(0.00, 1.00);
        }
        if let Some(v) = get_key(app_ini, "material", "light_inner_surface_opacity")
            .and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.inner_surface_opacity = v.clamp(0.00, 1.00);
        }
        if let Some(v) =
            get_key(app_ini, "material", "dark_kawase_offset").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.kawase_offset = v.clamp(0.0, 10.0);
        }
        if let Some(v) =
            get_key(app_ini, "material", "light_kawase_offset").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.kawase_offset = v.clamp(0.0, 10.0);
        }
        if let Some(v) = get_key(app_ini, "material", "dark_kawase_iterations")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            cfg.material_dark.kawase_iterations = v.clamp(0, 6);
        }
        if let Some(v) = get_key(app_ini, "material", "light_kawase_iterations")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            cfg.material_light.kawase_iterations = v.clamp(0, 6);
        }
        if let Some(v) = get_key(app_ini, "material", "dark_kawase_degrade")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            cfg.material_dark.kawase_degrade = v.clamp(1, 6);
        }
        if let Some(v) = get_key(app_ini, "material", "light_kawase_degrade")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            cfg.material_light.kawase_degrade = v.clamp(1, 6);
        }
        if let Some(v) =
            get_key(app_ini, "material", "dark_noise_strength").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.noise_strength = v.clamp(0.0, 0.2);
        }
        if let Some(v) =
            get_key(app_ini, "material", "light_noise_strength").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.noise_strength = v.clamp(0.0, 0.2);
        }
        if let Some(v) =
            get_key(app_ini, "material", "dark_vibrancy").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.vibrancy = v.clamp(-1.0, 2.0);
        }
        if let Some(v) =
            get_key(app_ini, "material", "light_vibrancy").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.vibrancy = v.clamp(-1.0, 2.0);
        }
        if let Some(v) =
            get_key(app_ini, "material", "dark_contrast").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_dark.contrast = v.clamp(0.5, 2.0);
        }
        if let Some(v) =
            get_key(app_ini, "material", "light_contrast").and_then(|s| parse_finite_f64(&s))
        {
            cfg.material_light.contrast = v.clamp(0.5, 2.0);
        }

        if let Some(b) =
            get_key(app_ini, "accent", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.accent_same_for_both = b;
        }
        if let Some(c) =
            get_key(app_ini, "accent", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.accent_dark = c.with_alpha(1.0);
        }
        if let Some(c) =
            get_key(app_ini, "accent", "light_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.accent_light = c.with_alpha(1.0);
        }
        if let Some(fc) = get_key(app_ini, "folders", "color").and_then(|s| FolderColor::parse(&s))
        {
            cfg.folder_color = fc;
        }

        if let Some(c) =
            get_key(app_ini, "tint", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.tint_dark = c.with_alpha(cfg.tint_dark.a);
        }
        if let Some(a) = get_key(app_ini, "tint", "dark_alpha").and_then(|s| parse_finite_f64(&s)) {
            cfg.tint_dark.a = a.clamp(0.0, 1.0);
        }
        let ini_light_tint_c =
            get_key(app_ini, "tint", "light_color").and_then(|s| RgbaColor::from_wayfire_str(&s));
        let ini_light_tint_a =
            get_key(app_ini, "tint", "light_alpha").and_then(|s| parse_finite_f64(&s));
        if ini_light_tint_c.is_some() || ini_light_tint_a.is_some() {
            let base = if is_v2 {
                cfg.tint_light
            } else {
                LEGACY_V1_TINT_LIGHT
            };
            let cand = ini_light_tint_c
                .unwrap_or(base)
                .with_alpha(ini_light_tint_a.unwrap_or(base.a).clamp(0.0, 1.0));
            let is_old_v1_stock =
                !is_v2 && rgba_matches_rgb_and_alpha(cand, LEGACY_V1_TINT_LIGHT, 0.005);
            if !is_old_v1_stock {
                cfg.tint_light = cand;
            }
        }

        if let Some(b) = get_key(app_ini, "outline", "enabled").and_then(|v| parse_ini_bool(&v)) {
            cfg.outline_enabled = b;
        }
        if let Some(c) =
            get_key(app_ini, "outline", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.outline_dark = c.with_alpha(cfg.outline_dark.a);
        }
        if let Some(a) =
            get_key(app_ini, "outline", "dark_opacity").and_then(|s| parse_finite_f64(&s))
        {
            cfg.outline_dark.a = a.clamp(0.0, 1.0);
        }
        let ini_light_out_c = get_key(app_ini, "outline", "light_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s));
        let ini_light_out_a =
            get_key(app_ini, "outline", "light_opacity").and_then(|s| parse_finite_f64(&s));
        if ini_light_out_c.is_some() || ini_light_out_a.is_some() {
            let base = if is_v2 {
                cfg.outline_light
            } else {
                LEGACY_V1_OUTLINE_LIGHT
            };
            let cand = ini_light_out_c
                .unwrap_or(base)
                .with_alpha(ini_light_out_a.unwrap_or(base.a).clamp(0.0, 1.0));
            let is_old_v1_stock =
                !is_v2 && rgba_matches_rgb_and_alpha(cand, LEGACY_V1_OUTLINE_LIGHT, 0.005);
            if !is_old_v1_stock {
                cfg.outline_light = cand;
            }
        }
        if let Some(b) =
            get_key(app_ini, "outline", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.outline_same_for_both = b;
        }

        if let Some(b) =
            get_key(app_ini, "shell_outline", "follow_window").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_follow_window = b;
        }
        if let Some(b) =
            get_key(app_ini, "shell_outline", "enabled").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_enabled = b;
        }
        if let Some(c) = get_key(app_ini, "shell_outline", "dark_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.shell_outline_dark = c.with_alpha(cfg.shell_outline_dark.a);
        }
        if let Some(a) =
            get_key(app_ini, "shell_outline", "dark_opacity").and_then(|s| parse_finite_f64(&s))
        {
            cfg.shell_outline_dark.a = a.clamp(0.0, 1.0);
        }
        let ini_light_shell_c = get_key(app_ini, "shell_outline", "light_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s));
        let ini_light_shell_a =
            get_key(app_ini, "shell_outline", "light_opacity").and_then(|s| parse_finite_f64(&s));
        if ini_light_shell_c.is_some() || ini_light_shell_a.is_some() {
            let base = if is_v2 {
                cfg.shell_outline_light
            } else {
                LEGACY_V1_SHELL_OUTLINE_LIGHT
            };
            let cand = ini_light_shell_c
                .unwrap_or(base)
                .with_alpha(ini_light_shell_a.unwrap_or(base.a).clamp(0.0, 1.0));
            let is_old_v1_stock =
                !is_v2 && rgba_matches_rgb_and_alpha(cand, LEGACY_V1_SHELL_OUTLINE_LIGHT, 0.005);
            if !is_old_v1_stock {
                cfg.shell_outline_light = cand;
            }
        }
        if let Some(b) =
            get_key(app_ini, "shell_outline", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_same_for_both = b;
        }

        if let Some(b) = get_key(app_ini, "bevel", "enabled").and_then(|v| parse_ini_bool(&v)) {
            cfg.bevel_enabled = b;
        }
        if let Some(c) =
            get_key(app_ini, "bevel", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.bevel_dark = c.with_alpha(cfg.bevel_dark.a);
        }
        if let Some(a) =
            get_key(app_ini, "bevel", "dark_opacity").and_then(|s| parse_finite_f64(&s))
        {
            cfg.bevel_dark.a = a.clamp(0.0, 1.0);
        }
        let ini_light_bevel_c =
            get_key(app_ini, "bevel", "light_color").and_then(|s| RgbaColor::from_wayfire_str(&s));
        let ini_light_bevel_a =
            get_key(app_ini, "bevel", "light_opacity").and_then(|s| parse_finite_f64(&s));
        if ini_light_bevel_c.is_some() || ini_light_bevel_a.is_some() {
            let base = if is_v2 {
                cfg.bevel_light
            } else {
                LEGACY_V1_BEVEL_LIGHT
            };
            let cand = ini_light_bevel_c
                .unwrap_or(base)
                .with_alpha(ini_light_bevel_a.unwrap_or(base.a).clamp(0.0, 1.0));
            let is_old_v1_stock =
                !is_v2 && rgba_matches_rgb_and_alpha(cand, LEGACY_V1_BEVEL_LIGHT, 0.005);
            if !is_old_v1_stock {
                cfg.bevel_light = cand;
            }
        }
        if let Some(b) = get_key(app_ini, "bevel", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.bevel_same_for_both = b;
        }

        // 4. For v2 homes, detect out-of-band external edits (e.g. wcm) to wayfire.ini [blur]
        //    against [projected] and import only changed valid values into the active mode.
        if is_v2 {
            if let (Some(wf_text), Some(proj_mode)) = (
                wf_text.as_deref(),
                get_key(app_ini, "projected", "mode").and_then(|m| ThemeMode::parse(&m)),
            ) {
                if proj_mode == mode {
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "kawase_offset")
                            .and_then(|s| parse_finite_f64(&s)),
                        get_key(app_ini, "projected", "kawase_offset")
                            .and_then(|s| parse_finite_f64(&s)),
                    ) {
                        if !approx_eq(wf_v, proj_v, 0.005) {
                            cfg.active_material_mut().kawase_offset = wf_v.clamp(0.0, 10.0);
                        }
                    }
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "kawase_iterations")
                            .and_then(|s| s.trim().parse::<i32>().ok()),
                        get_key(app_ini, "projected", "kawase_iterations")
                            .and_then(|s| s.trim().parse::<i32>().ok()),
                    ) {
                        if wf_v != proj_v {
                            cfg.active_material_mut().kawase_iterations = wf_v.clamp(0, 6);
                        }
                    }
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "kawase_degrade")
                            .and_then(|s| s.trim().parse::<i32>().ok()),
                        get_key(app_ini, "projected", "kawase_degrade")
                            .and_then(|s| s.trim().parse::<i32>().ok()),
                    ) {
                        if wf_v != proj_v {
                            cfg.active_material_mut().kawase_degrade = wf_v.clamp(1, 6);
                        }
                    }
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "noise_strength")
                            .and_then(|s| parse_finite_f64(&s)),
                        get_key(app_ini, "projected", "noise_strength")
                            .and_then(|s| parse_finite_f64(&s)),
                    ) {
                        if !approx_eq(wf_v, proj_v, 0.0005) {
                            cfg.active_material_mut().noise_strength = wf_v.clamp(0.0, 0.2);
                        }
                    }
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "vibrancy").and_then(|s| parse_finite_f64(&s)),
                        get_key(app_ini, "projected", "vibrancy")
                            .and_then(|s| parse_finite_f64(&s)),
                    ) {
                        if !approx_eq(wf_v, proj_v, 0.005) {
                            cfg.active_material_mut().vibrancy = wf_v.clamp(-1.0, 2.0);
                        }
                    }
                    if let (Some(wf_v), Some(proj_v)) = (
                        get_key(wf_text, "blur", "contrast").and_then(|s| parse_finite_f64(&s)),
                        get_key(app_ini, "projected", "contrast")
                            .and_then(|s| parse_finite_f64(&s)),
                    ) {
                        if !approx_eq(wf_v, proj_v, 0.005) {
                            cfg.active_material_mut().contrast = wf_v.clamp(0.5, 2.0);
                        }
                    }
                    if let (Some(wf_c), Some(proj_c)) = (
                        get_key(wf_text, "blur", "tint_color")
                            .and_then(|s| RgbaColor::from_wayfire_str(&s)),
                        get_key(app_ini, "projected", "tint_color")
                            .and_then(|s| RgbaColor::from_wayfire_str(&s)),
                    ) {
                        if wf_c.to_rgb_u8() != proj_c.to_rgb_u8() {
                            cfg.set_active_tint_color(wf_c);
                        }
                    }
                    if let (Some(wf_a), Some(proj_a)) = (
                        get_key(wf_text, "blur", "tint_alpha").and_then(|s| parse_finite_f64(&s)),
                        get_key(app_ini, "projected", "tint_alpha")
                            .and_then(|s| parse_finite_f64(&s)),
                    ) {
                        if !approx_eq(wf_a, proj_a, 0.005) {
                            cfg.set_active_tint_alpha(wf_a);
                        }
                    }
                }
            }
        }
    }

    cfg
}

/// Applies `AcrylicConfig` atomically to `appearance.ini`, `wayfire.ini`, `tokens-dark.css` /
/// `tokens-light.css`, `foot`, `Kvantum`, `hyprlock`, GTK live theme, and live shell daemons.
pub fn apply_acrylic_config(
    paths: &KansoPaths,
    cfg: &AcrylicConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    apply_appearance_pipeline(paths, cfg, false, dry_run)
}

/// Applies `AcrylicConfig` atomically with explicit control over whether a Dark <-> Light
/// mode switch transition (publishing `tokens.css`, `theme-state`, icon/Kvantum/Foot theme
/// switches, and default wallpaper swap) runs in the same atomic transaction.
pub fn apply_acrylic_config_with_mode_switch(
    paths: &KansoPaths,
    cfg: &AcrylicConfig,
    mode_switch: bool,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    apply_appearance_pipeline(paths, cfg, mode_switch, dry_run)
}

fn quantize_2dp(v: f64) -> f64 {
    (v.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

fn kvantum_reduction_pct(alpha: f64) -> u32 {
    let a = quantize_2dp(alpha);
    if a >= 0.995 {
        0
    } else {
        ((1.0 - a) * 100.0).round().clamp(0.0, 90.0) as u32
    }
}

fn foot_alpha_for(surface_opacity: f64) -> f64 {
    let a = quantize_2dp(surface_opacity);
    if a >= 0.995 {
        1.00
    } else if a <= 0.005 {
        0.00
    } else {
        a.clamp(0.00, 0.99)
    }
}

fn apply_appearance_pipeline(
    paths: &KansoPaths,
    cfg_in: &AcrylicConfig,
    mode_switch: bool,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut cfg = cfg_in.clone();
    cfg.material_dark = cfg.material_dark.clamped();
    cfg.material_light = cfg.material_light.clamped();
    let mut actions = Vec::new();

    let active_mat = *cfg.active_material();
    let active_tint = cfg.active_tint();
    let bg_alpha = quantize_2dp(active_mat.surface_opacity);
    let win_alpha = cfg.window_opacity.clamp(0.40, 1.00);
    let translucent_alpha = cfg.translucent_app_alpha.clamp(0.40, 1.00);
    let corner_radius = cfg.corner_radius.clamp(0, 20);
    let shell_radius = derive_shell_radius(corner_radius);
    let outline_width = if cfg.outline_enabled {
        FIXED_OUTLINE_WIDTH
    } else {
        0.0
    };
    let top_bevel_width = if cfg.bevel_enabled {
        DEFAULT_TOP_BEVEL_WIDTH
    } else {
        0.0
    };
    let shadow_radius = cfg.shadow_radius.clamp(0, 40);
    let (icon_theme, icon_theme_changed, folder_actions) = sync_folder_icon_theme(
        paths,
        cfg.mode,
        cfg.active_accent(),
        cfg.folder_color,
        dry_run,
    )?;
    actions.extend(folder_actions);
    let portal_scheme = match cfg.mode {
        ThemeMode::Dark => "prefer-dark",
        ThemeMode::Light => "prefer-light",
    };
    let kvantum_theme = match cfg.mode {
        ThemeMode::Dark => "KansoAcrylicDark",
        ThemeMode::Light => "KansoAcrylicLight",
    };
    let tokens_import = match cfg.mode {
        ThemeMode::Dark => "tokens-dark.css",
        ThemeMode::Light => "tokens-light.css",
    };
    let foot_theme_file = match cfg.mode {
        ThemeMode::Dark => "theme-dark.ini",
        ThemeMode::Light => "theme-light.ini",
    };

    // 1. Persist canonical v2 dual-mode appearance state in ~/.config/kanso/appearance.ini
    let app_ini_path = paths.appearance_ini();
    let existing_app_ini = fs::read_to_string(&app_ini_path).unwrap_or_default();
    let bool_str = |b: bool| if b { "true" } else { "false" }.to_string();
    let mat_d = cfg.material_dark;
    let mat_l = cfg.material_light;
    let app_updates = BTreeMap::from([
        (
            "meta".to_string(),
            BTreeMap::from([("version".to_string(), "2".to_string())]),
        ),
        (
            "geometry".to_string(),
            BTreeMap::from([
                ("corner_radius".to_string(), corner_radius.to_string()),
                ("shell_radius".to_string(), shell_radius.to_string()),
                (
                    "skip_csd_rounded_corners".to_string(),
                    bool_str(cfg.skip_csd_rounded_corners),
                ),
            ]),
        ),
        (
            "opacity".to_string(),
            BTreeMap::from([(
                "unfocused_window_opacity".to_string(),
                format!("{win_alpha:.2}"),
            )]),
        ),
        (
            "material".to_string(),
            BTreeMap::from([
                (
                    "dark_surface_opacity".to_string(),
                    format!("{:.2}", quantize_2dp(mat_d.surface_opacity)),
                ),
                (
                    "light_surface_opacity".to_string(),
                    format!("{:.2}", quantize_2dp(mat_l.surface_opacity)),
                ),
                (
                    "dark_inner_surface_opacity".to_string(),
                    format!("{:.2}", quantize_2dp(mat_d.inner_surface_opacity)),
                ),
                (
                    "light_inner_surface_opacity".to_string(),
                    format!("{:.2}", quantize_2dp(mat_l.inner_surface_opacity)),
                ),
                (
                    "dark_kawase_offset".to_string(),
                    format!("{:.2}", mat_d.kawase_offset),
                ),
                (
                    "light_kawase_offset".to_string(),
                    format!("{:.2}", mat_l.kawase_offset),
                ),
                (
                    "dark_kawase_iterations".to_string(),
                    mat_d.kawase_iterations.to_string(),
                ),
                (
                    "light_kawase_iterations".to_string(),
                    mat_l.kawase_iterations.to_string(),
                ),
                (
                    "dark_kawase_degrade".to_string(),
                    mat_d.kawase_degrade.to_string(),
                ),
                (
                    "light_kawase_degrade".to_string(),
                    mat_l.kawase_degrade.to_string(),
                ),
                (
                    "dark_noise_strength".to_string(),
                    format!("{:.3}", mat_d.noise_strength),
                ),
                (
                    "light_noise_strength".to_string(),
                    format!("{:.3}", mat_l.noise_strength),
                ),
                (
                    "dark_vibrancy".to_string(),
                    format!("{:.2}", mat_d.vibrancy),
                ),
                (
                    "light_vibrancy".to_string(),
                    format!("{:.2}", mat_l.vibrancy),
                ),
                (
                    "dark_contrast".to_string(),
                    format!("{:.2}", mat_d.contrast),
                ),
                (
                    "light_contrast".to_string(),
                    format!("{:.2}", mat_l.contrast),
                ),
            ]),
        ),
        (
            "projected".to_string(),
            BTreeMap::from([
                ("mode".to_string(), cfg.mode.as_str().to_string()),
                (
                    "kawase_offset".to_string(),
                    format!("{:.2}", active_mat.kawase_offset),
                ),
                (
                    "kawase_iterations".to_string(),
                    active_mat.kawase_iterations.to_string(),
                ),
                (
                    "kawase_degrade".to_string(),
                    active_mat.kawase_degrade.to_string(),
                ),
                (
                    "noise_strength".to_string(),
                    format!("{:.3}", active_mat.noise_strength),
                ),
                (
                    "vibrancy".to_string(),
                    format!("{:.2}", active_mat.vibrancy),
                ),
                (
                    "contrast".to_string(),
                    format!("{:.2}", active_mat.contrast),
                ),
                ("tint_color".to_string(), active_tint.to_hex()),
                (
                    "tint_alpha".to_string(),
                    format!("{:.2}", active_tint.a.clamp(0.0, 1.0)),
                ),
            ]),
        ),
        (
            "accent".to_string(),
            BTreeMap::from([
                ("dark_color".to_string(), cfg.accent_dark.to_hex()),
                ("light_color".to_string(), cfg.accent_light.to_hex()),
                (
                    "same_for_both".to_string(),
                    bool_str(cfg.accent_same_for_both),
                ),
            ]),
        ),
        (
            "folders".to_string(),
            BTreeMap::from([("color".to_string(), cfg.folder_color.as_str().to_string())]),
        ),
        (
            "tint".to_string(),
            BTreeMap::from([
                ("dark_color".to_string(), cfg.tint_dark.to_hex()),
                (
                    "dark_alpha".to_string(),
                    format!("{:.2}", cfg.tint_dark.a.clamp(0.0, 1.0)),
                ),
                ("light_color".to_string(), cfg.tint_light.to_hex()),
                (
                    "light_alpha".to_string(),
                    format!("{:.2}", cfg.tint_light.a.clamp(0.0, 1.0)),
                ),
            ]),
        ),
        (
            "outline".to_string(),
            BTreeMap::from([
                ("enabled".to_string(), bool_str(cfg.outline_enabled)),
                ("dark_color".to_string(), cfg.outline_dark.to_hex()),
                (
                    "dark_opacity".to_string(),
                    format!("{:.2}", cfg.outline_dark.a.clamp(0.0, 1.0)),
                ),
                ("light_color".to_string(), cfg.outline_light.to_hex()),
                (
                    "light_opacity".to_string(),
                    format!("{:.2}", cfg.outline_light.a.clamp(0.0, 1.0)),
                ),
                (
                    "same_for_both".to_string(),
                    bool_str(cfg.outline_same_for_both),
                ),
            ]),
        ),
        (
            "shell_outline".to_string(),
            BTreeMap::from([
                (
                    "follow_window".to_string(),
                    bool_str(cfg.shell_outline_follow_window),
                ),
                ("enabled".to_string(), bool_str(cfg.shell_outline_enabled)),
                ("dark_color".to_string(), cfg.shell_outline_dark.to_hex()),
                (
                    "dark_opacity".to_string(),
                    format!("{:.2}", cfg.shell_outline_dark.a.clamp(0.0, 1.0)),
                ),
                ("light_color".to_string(), cfg.shell_outline_light.to_hex()),
                (
                    "light_opacity".to_string(),
                    format!("{:.2}", cfg.shell_outline_light.a.clamp(0.0, 1.0)),
                ),
                (
                    "same_for_both".to_string(),
                    bool_str(cfg.shell_outline_same_for_both),
                ),
            ]),
        ),
        (
            "bevel".to_string(),
            BTreeMap::from([
                ("enabled".to_string(), bool_str(cfg.bevel_enabled)),
                ("dark_color".to_string(), cfg.bevel_dark.to_hex()),
                (
                    "dark_opacity".to_string(),
                    format!("{:.2}", cfg.bevel_dark.a.clamp(0.0, 1.0)),
                ),
                ("light_color".to_string(), cfg.bevel_light.to_hex()),
                (
                    "light_opacity".to_string(),
                    format!("{:.2}", cfg.bevel_light.a.clamp(0.0, 1.0)),
                ),
                (
                    "same_for_both".to_string(),
                    bool_str(cfg.bevel_same_for_both),
                ),
            ]),
        ),
    ]);
    let next_app_ini = update_sections(&existing_app_ini, &app_updates, true);
    actions.push(write_or_plan(&app_ini_path, &next_app_ini, dry_run)?);

    // 2. Update ~/.config/wayfire.ini ([core], [expo], [blur], [pixdecor], [scale], [window-rules], [autostart])
    let wf_path = paths.wayfire_ini();
    let existing_wf = fs::read_to_string(&wf_path).unwrap_or_default();
    // Remove any legacy created-time global opacity rule so newly opened focused windows stay 100%.
    let mut cleaned_wf = remove_key(&existing_wf, "window-rules", "rule_kanso_window_opacity");
    if cfg.opaque_apps.iter().all(|a| a.trim().is_empty()) {
        cleaned_wf = remove_key(&cleaned_wf, "window-rules", "rule_media_opaque");
    }
    if cfg.translucent_apps.iter().all(|a| a.trim().is_empty()) {
        cleaned_wf = remove_key(&cleaned_wf, "window-rules", "rule_electron_acrylic");
    }
    let mut updates: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    if mode_switch {
        updates.insert(
            "core".to_string(),
            BTreeMap::from([(
                "background_color".to_string(),
                "0.0 0.0 0.0 1.0".to_string(),
            )]),
        );
        let expo_bg = match cfg.mode {
            ThemeMode::Dark => "0.075 0.075 0.075 1.0",
            ThemeMode::Light => "0.935 0.935 0.935 1.0",
        };
        updates.insert(
            "expo".to_string(),
            BTreeMap::from([("background".to_string(), expo_bg.to_string())]),
        );
    }

    if !existing_wf.contains("kanso-session.target") {
        updates.insert(
            "autostart".to_string(),
            BTreeMap::from([(
                "opacity_watcher".to_string(),
                "kanso-settings watch-opacity".to_string(),
            )]),
        );
    }

    updates.insert(
        "blur".to_string(),
        BTreeMap::from([
            ("method".to_string(), "kawase".to_string()),
            (
                "kawase_offset".to_string(),
                format!("{:.2}", active_mat.kawase_offset),
            ),
            (
                "kawase_iterations".to_string(),
                active_mat.kawase_iterations.to_string(),
            ),
            (
                "kawase_degrade".to_string(),
                active_mat.kawase_degrade.to_string(),
            ),
            (
                "noise_strength".to_string(),
                format!("{:.3}", active_mat.noise_strength),
            ),
            (
                "vibrancy".to_string(),
                format!("{:.2}", active_mat.vibrancy),
            ),
            (
                "contrast".to_string(),
                format!("{:.2}", active_mat.contrast),
            ),
            (
                "tint_color".to_string(),
                active_tint.with_alpha(1.0).to_wayfire_str(),
            ),
            (
                "tint_alpha".to_string(),
                format!("{:.2}", active_tint.a.clamp(0.0, 1.0)),
            ),
            (
                "opaque_views".to_string(),
                build_view_matcher("contains", &cfg.opaque_apps),
            ),
            (
                "opaque_background_color".to_string(),
                opaque_background_color_for_mode(cfg.mode).to_string(),
            ),
        ]),
    );

    // pixdecor ONLY renders rounded corners, outlines, top bevels, and drop shadows when overlay_engine is enabled.
    let overlay_engine =
        if corner_radius > 0 || shadow_radius > 0 || outline_width > 0.0 || top_bevel_width > 0.0 {
            "rounded_corners"
        } else {
            "none"
        };

    let pal = neutral_pixdecor_palette(cfg.mode);
    let pix_alpha = if bg_alpha >= 0.995 { 1.00 } else { bg_alpha };
    let active_outline = cfg.active_outline();
    let inactive_outline = inactive_outline_for_mode(cfg.mode, active_outline);
    let active_bevel = cfg.active_bevel();
    let inactive_bevel = inactive_bevel_for_mode(cfg.mode, active_bevel);

    updates.insert(
        "pixdecor".to_string(),
        BTreeMap::from([
            ("overlay_engine".to_string(), overlay_engine.to_string()),
            (
                "rounded_corner_radius".to_string(),
                corner_radius.to_string(),
            ),
            (
                "csd_rounded_corners".to_string(),
                bool_str(!cfg.skip_csd_rounded_corners),
            ),
            ("border_size".to_string(), "0".to_string()),
            ("outline_width".to_string(), format!("{:.1}", outline_width)),
            (
                "top_bevel_width".to_string(),
                format!("{:.1}", top_bevel_width),
            ),
            ("shadow_radius".to_string(), shadow_radius.to_string()),
            (
                "shadow_offset_y".to_string(),
                cfg.shadow_offset_y.clamp(-100, 100).to_string(),
            ),
            ("shadow_color".to_string(), pal.shadow.to_wayfire_str()),
            (
                "inactive_shadow_color".to_string(),
                pal.inactive_shadow.to_wayfire_str(),
            ),
            ("shadow_vertical_bias".to_string(), "1.0".to_string()),
            (
                "fg_color".to_string(),
                pal.fg.premultiplied_with_alpha(pix_alpha).to_wayfire_str(),
            ),
            (
                "bg_color".to_string(),
                pal.bg.premultiplied_with_alpha(pix_alpha).to_wayfire_str(),
            ),
            ("fg_text_color".to_string(), pal.fg_text.to_wayfire_str()),
            ("bg_text_color".to_string(), pal.bg_text.to_wayfire_str()),
            ("button_color".to_string(), pal.button.to_wayfire_str()),
            ("outline_color".to_string(), active_outline.to_wayfire_str()),
            (
                "inactive_outline_color".to_string(),
                inactive_outline.to_wayfire_str(),
            ),
            ("top_bevel_color".to_string(), active_bevel.to_wayfire_str()),
            (
                "inactive_top_bevel_color".to_string(),
                inactive_bevel.to_wayfire_str(),
            ),
        ]),
    );

    // Scale header bars sit over unblurred previews, so derive high-legibility opacity from
    // the active mode's surface_opacity while keeping border_color as a structural hairline.
    let (scale_bg, scale_text, scale_border, scale_backdrop) = match cfg.mode {
        ThemeMode::Dark => {
            let a = (0.85 + 0.10 * bg_alpha).clamp(0.85, 0.95);
            (
                format!("0.086 0.086 0.086 {a:.3}"),
                "0.950 0.950 0.950 0.920",
                "1.000 1.000 1.000 0.160",
                "0.000 0.000 0.000 0.280",
            )
        }
        ThemeMode::Light => {
            let a = (0.89 + 0.08 * bg_alpha).clamp(0.89, 0.97);
            (
                format!("0.965 0.965 0.965 {a:.3}"),
                "0.094 0.094 0.094 0.920",
                "0.000 0.000 0.000 0.200",
                "0.000 0.000 0.000 0.160",
            )
        }
    };
    updates.insert(
        "scale".to_string(),
        BTreeMap::from([
            ("bg_color".to_string(), scale_bg),
            ("text_color".to_string(), scale_text.to_string()),
            ("border_color".to_string(), scale_border.to_string()),
            (
                "highlight_color".to_string(),
                cfg.active_accent().with_alpha(0.85).to_wayfire_str(),
            ),
            (
                "close_hover_color".to_string(),
                "0.882 0.114 0.282 0.940".to_string(),
            ),
            ("backdrop_color".to_string(), scale_backdrop.to_string()),
        ]),
    );

    let mut rule_map = BTreeMap::new();
    if let Some(opaque_rule) = build_window_rule("contains", &cfg.opaque_apps, 1.0) {
        rule_map.insert("rule_media_opaque".to_string(), opaque_rule);
    }
    if let Some(translucent_rule) =
        build_window_rule("is", &cfg.translucent_apps, translucent_alpha)
    {
        rule_map.insert("rule_electron_acrylic".to_string(), translucent_rule);
    }
    if !rule_map.is_empty() {
        updates.insert("window-rules".to_string(), rule_map);
    }

    let updated_wf = update_sections(&cleaned_wf, &updates, true);
    actions.push(write_or_plan(&wf_path, &updated_wf, dry_run)?);

    // 3. Render pure neutral grayscale tokens + per-mode material/Accent/Outline/Bevel into
    //    tokens-dark.css & tokens-light.css independently (never clobbering the inactive mode).
    let mut active_tokens_changed = false;

    for (mode, token_path, mat, accent, outline, bevel) in [
        (
            ThemeMode::Dark,
            paths.tokens_dark_css(),
            cfg.material_dark,
            cfg.accent_dark,
            cfg.outline_dark,
            cfg.bevel_dark,
        ),
        (
            ThemeMode::Light,
            paths.tokens_light_css(),
            cfg.material_light,
            cfg.accent_light,
            cfg.outline_light,
            cfg.bevel_light,
        ),
    ] {
        let mode_bg_alpha = quantize_2dp(mat.surface_opacity);
        let mode_inner_alpha = quantize_2dp(mat.inner_surface_opacity);
        let (mode_bar_alpha, mode_popover_alpha) = derived_token_alphas(mode, mode_bg_alpha);
        if token_path.is_file() || mode_switch {
            let existing = fs::read_to_string(&token_path).ok();
            let eff_outline = if cfg.outline_enabled {
                outline
            } else {
                outline.with_alpha(0.0)
            };
            let eff_shell_outline = cfg.effective_shell_outline_for_mode(mode);
            let eff_bevel = if cfg.bevel_enabled {
                bevel
            } else {
                bevel.with_alpha(0.0)
            };
            let eff_bevel_inactive = if cfg.bevel_enabled {
                inactive_bevel_for_mode(mode, bevel)
            } else {
                bevel.with_alpha(0.0)
            };
            let next = render_tokens_css_with_all_chrome(
                mode,
                mode_bg_alpha,
                mode_inner_alpha,
                mode_bar_alpha,
                mode_popover_alpha,
                accent,
                eff_outline,
                eff_shell_outline,
                eff_bevel,
                eff_bevel_inactive,
            );
            let changed = existing.as_deref() != Some(next.as_str());
            if mode == cfg.mode && changed {
                active_tokens_changed = true;
            }
            if mode == cfg.mode || changed || !token_path.is_file() {
                actions.push(write_or_plan(&token_path, &next, dry_run)?);
            }
        }
    }

    // 3b. Render generated shell/popover geometry stylesheet (~/.config/kanso/geometry.css)
    let geometry_path = paths.geometry_css();
    let next_geometry = render_geometry_css(corner_radius);
    let existing_geometry = fs::read_to_string(&geometry_path).ok();
    let geometry_changed = existing_geometry.as_deref() != Some(next_geometry.as_str());
    if geometry_changed || !geometry_path.is_file() {
        actions.push(write_or_plan(&geometry_path, &next_geometry, dry_run)?);
    }

    // 4. Keep Foot terminal palettes synced independently with each mode's Glass Surface Opacity
    for (mode, foot_path, section, mat) in [
        (
            ThemeMode::Dark,
            paths.foot_theme_dark(),
            "colors-dark",
            cfg.material_dark,
        ),
        (
            ThemeMode::Light,
            paths.foot_theme_light(),
            "colors-light",
            cfg.material_light,
        ),
    ] {
        if foot_path.is_file() {
            let text = fs::read_to_string(&foot_path)?;
            let foot_alpha = foot_alpha_for(mat.surface_opacity);
            let foot_updates = BTreeMap::from([(
                section.to_string(),
                BTreeMap::from([("alpha".to_string(), format!("{foot_alpha:.2}"))]),
            )]);
            let next = update_sections(&text, &foot_updates, false);
            if mode == cfg.mode || next != text {
                actions.push(write_or_plan(&foot_path, &next, dry_run)?);
            }
        }
    }
    if mode_switch {
        let foot_theme = paths.foot_theme_ini();
        if foot_theme.parent().is_some_and(Path::is_dir) {
            actions.push(write_or_plan(
                &foot_theme,
                &format!(
                    "# Active Kanso OS Foot Palette (mode: {})\ninclude=~/.config/foot/{foot_theme_file}\n",
                    cfg.mode.as_str()
                ),
                dry_run,
            )?);
        }
    }

    // 4b. Keep Qt5ct, Qt6ct & Kvantum active theme, separate per-mode window/menu opacity, and accents synced
    for (mode, dark, theme_name, mat, accent) in [
        (
            ThemeMode::Dark,
            true,
            "KansoAcrylicDark",
            cfg.material_dark,
            cfg.accent_dark,
        ),
        (
            ThemeMode::Light,
            false,
            "KansoAcrylicLight",
            cfg.material_light,
            cfg.accent_light,
        ),
    ] {
        let user_dir = paths.kvantum_user_theme_dir(dark);
        let sys_dir = paths.kvantum_system_theme_dir(dark);
        let user_cfg = user_dir.join(format!("{theme_name}.kvconfig"));
        let sys_cfg = sys_dir.join(format!("{theme_name}.kvconfig"));
        let existing_user = if user_cfg.is_file() {
            Some(fs::read_to_string(&user_cfg)?)
        } else {
            None
        };
        let source_text = existing_user.clone().or_else(|| {
            if sys_cfg.is_file() {
                fs::read_to_string(&sys_cfg).ok()
            } else {
                None
            }
        });
        if let Some(existing) = source_text {
            let mode_bg = quantize_2dp(mat.surface_opacity);
            let (_, mode_pop) = derived_token_alphas(mode, mode_bg);
            let win_reduce = kvantum_reduction_pct(mode_bg);
            // Match the GTK menu mix, whose doubled alpha saturates at 1.
            let menu_alpha = mode_pop + 0.4 * mode_pop.min(1.0 - mode_pop);
            let menu_reduce = kvantum_reduction_pct(menu_alpha);
            let next =
                sync_kvantum_theme_kvconfig_split(&existing, win_reduce, menu_reduce, accent);
            if mode == cfg.mode || existing_user.as_deref() != Some(next.as_str()) {
                actions.push(write_or_plan(&user_cfg, &next, dry_run)?);
            }
            let user_svg = user_dir.join(format!("{theme_name}.svg"));
            let sys_svg = sys_dir.join(format!("{theme_name}.svg"));
            if !dry_run && !user_svg.exists() && sys_svg.is_file() {
                if let Some(parent) = user_svg.parent() {
                    fs::create_dir_all(parent)?;
                }
                let _ = std::os::unix::fs::symlink(&sys_svg, &user_svg);
            }
        }
    }
    if mode_switch || icon_theme_changed {
        for qt_path in [paths.qt5ct_conf(), paths.qt6ct_conf()] {
            if qt_path.is_file() {
                let text = fs::read_to_string(&qt_path)?;
                let mut qt_app = BTreeMap::from([("icon_theme".to_string(), icon_theme.clone())]);
                if mode_switch {
                    qt_app.insert("style".to_string(), "kvantum".to_string());
                }
                let qt_updates = BTreeMap::from([("Appearance".to_string(), qt_app)]);
                let next = update_sections(&text, &qt_updates, false);
                actions.push(write_or_plan(&qt_path, &next, dry_run)?);
            }
        }
    }
    if mode_switch {
        let kv_conf = paths.kvantum_conf();
        if kv_conf.is_file() {
            let text = fs::read_to_string(&kv_conf)?;
            let kv_updates = BTreeMap::from([(
                "General".to_string(),
                BTreeMap::from([("theme".to_string(), kvantum_theme.to_string())]),
            )]);
            let next = update_sections(&text, &kv_updates, false);
            actions.push(write_or_plan(&kv_conf, &next, dry_run)?);
        }
    }

    // 4c. Keep Hyprlock palette, blur tuning, accent check_color, and default/gradient wallpaper synced
    let mut swapped_wallpaper: Option<PathBuf> = if mode_switch {
        Some(paths.default_wallpaper(cfg.mode == ThemeMode::Dark))
    } else {
        None
    };
    let hyprlock_path = paths.hyprlock_conf();
    if hyprlock_path.is_file() {
        let existing_hypr = fs::read_to_string(&hyprlock_path)?;
        let (next_hypr, swapped_path) =
            sync_hyprlock_conf_with_target(&existing_hypr, &cfg, paths, mode_switch);
        swapped_wallpaper = swapped_path;
        if next_hypr != existing_hypr || mode_switch {
            actions.push(write_or_plan(&hyprlock_path, &next_hypr, dry_run)?);
        }
    }

    // 4d. If the active wallpaper is Kanso's generated Gradient wallpaper, keep its PNG
    //     in sync with the active mode and accent color (preserving each mode's seed).
    let active_wall_after = swapped_wallpaper
        .clone()
        .unwrap_or_else(|| read_current_wallpaper(paths));
    if crate::wallpaper::is_gradient_wallpaper(paths, &active_wall_after) {
        let lib = crate::wallpaper::WallpaperLibrary::load(paths);
        let seed = lib.gradient.for_mode(cfg.mode).seed;
        let (grad_path, rendered) = crate::wallpaper::ensure_gradient_wallpaper(
            paths,
            cfg.mode,
            cfg.active_accent(),
            seed,
            false,
            dry_run,
        )?;
        if rendered {
            if dry_run {
                actions.push(format!(
                    "[DRY-RUN] generate {} gradient wallpaper {} (seed={seed:#x}, accent={})",
                    cfg.mode.as_str(),
                    grad_path.display(),
                    cfg.active_accent().to_hex()
                ));
            } else {
                actions.push(format!(
                    "[GENERATED] {} (mode={}, seed={seed:#x}, accent={})",
                    grad_path.display(),
                    cfg.mode.as_str(),
                    cfg.active_accent().to_hex()
                ));
            }
            swapped_wallpaper = Some(grad_path);
        } else if swapped_wallpaper.is_some() {
            swapped_wallpaper = Some(grad_path);
        }
    }

    // 5. Write GTK3/GTK4 theme wrapper & settings.ini BEFORE publishing mode pointers & notifications
    let current_gtk_theme = read_current_gtk_theme(paths);
    let gtk_theme_matches_mode = match cfg.mode {
        ThemeMode::Dark => {
            current_gtk_theme == "Kanso-a-dark" || current_gtk_theme == "Kanso-b-dark"
        }
        ThemeMode::Light => current_gtk_theme == "Kanso-a" || current_gtk_theme == "Kanso-b",
    };
    let css_needs_reload =
        mode_switch || active_tokens_changed || geometry_changed || !gtk_theme_matches_mode;
    let should_reload_gtk = css_needs_reload || icon_theme_changed;
    let mut live_gtk_target: Option<(&'static str, String)> = None;
    if should_reload_gtk {
        let next_theme = if css_needs_reload {
            actions.extend(ensure_kanso_gtk_themes(paths, dry_run)?);
            next_kanso_gtk_theme(&current_gtk_theme, cfg.mode).to_string()
        } else {
            current_gtk_theme.clone()
        };
        let gnome_accent = nearest_gnome_accent_color(cfg.active_accent());

        let mut settings_map = BTreeMap::from([
            ("gtk-theme-name".to_string(), next_theme.clone()),
            (
                "gtk-application-prefer-dark-theme".to_string(),
                "0".to_string(),
            ),
        ]);
        if mode_switch || icon_theme_changed {
            settings_map.insert("gtk-icon-theme-name".to_string(), icon_theme.clone());
        }
        let gtk_updates = BTreeMap::from([("Settings".to_string(), settings_map)]);
        for ini_path in [paths.gtk3_settings_ini(), paths.gtk4_settings_ini()] {
            if ini_path.is_file() {
                let text = fs::read_to_string(&ini_path)?;
                let updated = update_sections(&text, &gtk_updates, false);
                actions.push(write_or_plan(&ini_path, &updated, dry_run)?);
            }
        }
        live_gtk_target = Some((gnome_accent, next_theme));
    }

    // 5b. Publish active tokens.css pointer & theme-state LAST so readers never see the new mode
    //     before target tokens-{dark,light}.css, wayfire.ini, Foot, Kvantum, and GTK files are ready.
    if mode_switch {
        actions.push(write_or_plan(
            &paths.tokens_css(),
            &format!(
                "/* Active Kanso OS Acrylic Design Tokens (mode: {}) */\n@import url(\"{tokens_import}\");\n",
                cfg.mode.as_str()
            ),
            dry_run,
        )?);
        actions.push(write_or_plan(
            &paths.theme_state(),
            &format!("{}\n", cfg.mode.as_str()),
            dry_run,
        )?);
    }

    // 6. All file writes are complete — now notify live GTK/portal, shell daemons, wallpaper & Wayfire IPC
    let notify_settings_daemon =
        mode_switch && env::var("KANSO_SETTINGS_INTERNAL").as_deref() != Ok("1");

    if dry_run {
        if let Some((gnome_accent, next_theme)) = live_gtk_target {
            if mode_switch {
                actions.push(format!(
                    "[DRY-RUN] exec gsettings set org.gnome.desktop.interface color-scheme {portal_scheme}"
                ));
            }
            if mode_switch || icon_theme_changed {
                actions.push(format!(
                    "[DRY-RUN] exec gsettings set org.gnome.desktop.interface icon-theme {icon_theme}"
                ));
            }
            actions.push(format!(
                "[DRY-RUN] exec gsettings set org.gnome.desktop.interface accent-color {gnome_accent}"
            ));
            actions.push(format!(
                "[DRY-RUN] exec gsettings set org.gnome.desktop.interface gtk-theme {next_theme}"
            ));
        }
        actions.push("[DRY-RUN] exec kanso-notifications reload".to_string());
        actions.push("[DRY-RUN] exec kanso-launcher reload".to_string());
        actions.push("[DRY-RUN] exec kanso-switcher reload".to_string());
        actions.push("[DRY-RUN] exec kanso-volume reload".to_string());
        actions.push("[DRY-RUN] exec kanso-calendar reload".to_string());
        actions.push("[DRY-RUN] exec kanso-window-menu reload".to_string());
        if notify_settings_daemon {
            actions.push("[DRY-RUN] exec kanso-settings reload".to_string());
        }
        if let Some(ref target_wall) = swapped_wallpaper {
            let fit = crate::wallpaper::read_wallpaper_fit(paths);
            let fill_color = crate::wallpaper::fill_color_hex_for_mode(cfg.mode);
            actions.push(format!(
                "[DRY-RUN] exec awww img {} --resize {} --fill-color {fill_color} --transition-type fade --transition-duration 0.35 --transition-fps 60",
                target_wall.display(),
                fit.awww_arg()
            ));
        }
        actions.push(format!(
            "[DRY-RUN] ipc wayfire wf/alpha/set-view-alpha (unfocused={win_alpha:.2}, focused=1.00, translucent_app_alpha={translucent_alpha:.2})"
        ));
    } else if paths.is_live_home() {
        if let Some((gnome_accent, ref next_theme)) = live_gtk_target {
            if mode_switch {
                if !apply_dconf_full_interface_batch(
                    portal_scheme,
                    gnome_accent,
                    &icon_theme,
                    next_theme,
                ) {
                    for (key, val) in [
                        ("color-scheme", portal_scheme),
                        ("accent-color", gnome_accent),
                        ("icon-theme", icon_theme.as_str()),
                        ("gtk-theme", next_theme.as_str()),
                    ] {
                        let _ = Command::new("gsettings")
                            .args(["set", "org.gnome.desktop.interface", key, val])
                            .status();
                    }
                }
            } else if icon_theme_changed {
                if !apply_dconf_interface_with_icons_batch(gnome_accent, &icon_theme, next_theme) {
                    for (key, val) in [
                        ("accent-color", gnome_accent),
                        ("icon-theme", icon_theme.as_str()),
                        ("gtk-theme", next_theme.as_str()),
                    ] {
                        let _ = Command::new("gsettings")
                            .args(["set", "org.gnome.desktop.interface", key, val])
                            .status();
                    }
                }
            } else if !apply_dconf_interface_batch(gnome_accent, next_theme) {
                for (key, val) in [
                    ("accent-color", gnome_accent),
                    ("gtk-theme", next_theme.as_str()),
                ] {
                    let _ = Command::new("gsettings")
                        .args(["set", "org.gnome.desktop.interface", key, val])
                        .status();
                }
            }
        }

        let mut reload_bins: Vec<&'static str> = vec![
            "kanso-notifications",
            "kanso-launcher",
            "kanso-switcher",
            "kanso-volume",
            "kanso-calendar",
            "kanso-window-menu",
        ];
        if notify_settings_daemon {
            reload_bins.push("kanso-settings");
        }
        dispatch_shell_reloads_parallel(&reload_bins);

        if let Some(ref target_wall) = swapped_wallpaper {
            let wp_str = target_wall.display().to_string();
            let fit = crate::wallpaper::read_wallpaper_fit(paths);
            let fill_color = crate::wallpaper::fill_color_hex_for_mode(cfg.mode);
            crate::wallpaper::spawn_awww_img(&wp_str, fit, fill_color);
        }

        let _ = apply_live_window_opacity_ipc(&cfg);
        if win_alpha < 0.995 {
            ensure_opacity_watcher_running();
        }
    }

    Ok(actions)
}

/// Computes the compositor alpha for a single Wayfire toplevel view.
///
/// The currently focused (selected) window, fullscreen views, and `opaque_apps` always stay at 1.00.
pub fn compute_view_target_alpha(
    cfg: &AcrylicConfig,
    activated: bool,
    fullscreen: bool,
    app_id: &str,
) -> f64 {
    if activated || fullscreen {
        return 1.0;
    }
    let app_lower = app_id.to_ascii_lowercase();
    if cfg
        .opaque_apps
        .iter()
        .any(|a| !a.trim().is_empty() && app_lower.contains(&a.trim().to_ascii_lowercase()))
    {
        return 1.0;
    }
    let base_alpha = cfg.window_opacity.clamp(0.40, 1.00);
    let translucent_alpha = cfg.translucent_app_alpha.clamp(0.40, 1.00);
    if cfg
        .translucent_apps
        .iter()
        .any(|a| !a.trim().is_empty() && app_lower == a.trim().to_ascii_lowercase())
    {
        return base_alpha.min(translucent_alpha);
    }
    base_alpha
}

/// Applies explicit compositor opacity live to all currently mapped Wayfire toplevel windows,
/// keeping the focused (selected) window, fullscreen views, and exempt apps at 100%.
pub fn apply_live_window_opacity_ipc(cfg: &AcrylicConfig) -> io::Result<()> {
    let Some(sock) = discover_wayfire_socket() else {
        return Ok(());
    };
    match apply_view_opacity(&sock, cfg, None)? {
        OpacityUpdate::AlphaUnavailable => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Wayfire alpha plugin unavailable",
        )),
        _ => Ok(()),
    }
}

const SET_ALPHA: &str = "wf/alpha/set-view-alpha";

#[derive(Debug, PartialEq, Eq)]
enum OpacityUpdate {
    NoTargets,
    Applied,
    AlphaUnavailable,
}

fn alpha_reply(reply: &Value, id: u64) -> io::Result<OpacityUpdate> {
    if reply["result"] == "ok" && reply.get("error").is_none() {
        return Ok(OpacityUpdate::Applied);
    }
    if reply["error"] == "No such method found!" && reply["method"] == SET_ALPHA {
        return Ok(OpacityUpdate::AlphaUnavailable);
    }
    // Wayfire wraps handler exceptions. Ignore only the requested view
    // disappearing between list-views and this write.
    if let Some(error) = reply["error"].as_str() {
        let missing = format!("No view with id={id}");
        if error == missing
            || error
                == format!(
                    "Error during execution of the handler for method \"{SET_ALPHA}\": {missing}"
                )
        {
            return Ok(OpacityUpdate::NoTargets);
        }
    }
    Err(io::Error::other(format!(
        "Wayfire opacity update failed: {reply}"
    )))
}

fn apply_view_opacity(
    sock: &Path,
    cfg: &AcrylicConfig,
    snapshot: Option<Value>,
) -> io::Result<OpacityUpdate> {
    // Initial snapshots come from the watch. For later events, share one
    // short-lived command connection between the query and all writes.
    let connect = || kanso_wayfire_ipc::connect(sock, Duration::from_millis(250));
    let mut commands = None;
    let views = match snapshot {
        Some(views) => views,
        None => kanso_wayfire_ipc::request(
            commands.insert(connect()?),
            "window-rules/list-views",
            json!({}),
        )?,
    };
    let views = views
        .as_array()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected Wayfire view list"))?;
    let mut outcome = OpacityUpdate::NoTargets;
    for v in views {
        let (Some(mapped), Some(view_type), Some(id)) =
            (v["mapped"].as_bool(), v["type"].as_str(), v["id"].as_u64())
        else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Wayfire view",
            ));
        };
        if !mapped || view_type != "toplevel" {
            continue;
        }
        let activated = v.get("activated").and_then(Value::as_bool).unwrap_or(false);
        let fullscreen = v
            .get("fullscreen")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let app_id = v.get("app-id").and_then(Value::as_str).unwrap_or("");

        let target = compute_view_target_alpha(cfg, activated, fullscreen, app_id);
        let stream = match &mut commands {
            Some(stream) => stream,
            None => commands.insert(connect()?),
        };
        let reply = kanso_wayfire_ipc::request(
            stream,
            SET_ALPHA,
            json!({ "view-id": id, "alpha": target }),
        )?;
        match alpha_reply(&reply, id)? {
            OpacityUpdate::AlphaUnavailable => return Ok(OpacityUpdate::AlphaUnavailable),
            OpacityUpdate::Applied => outcome = OpacityUpdate::Applied,
            OpacityUpdate::NoTargets => continue,
        }
    }
    Ok(outcome)
}

/// Pure helper that locates the Wayfire view ID of the currently activated toplevel window
/// belonging to `pid` (and matching `expected_title`), returning `None` if the user has focused
/// another window or a child dialog.
pub fn find_active_view_id_for_process(
    views: &[Value],
    pid: u32,
    expected_title: &str,
) -> Option<u64> {
    let target_pid = pid as i64;
    for v in views {
        let mapped = v.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        let activated = v.get("activated").and_then(Value::as_bool).unwrap_or(false);
        let view_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let view_pid = v.get("pid").and_then(Value::as_i64).unwrap_or(-1);
        let title = v.get("title").and_then(Value::as_str).unwrap_or("");
        if mapped
            && activated
            && view_type == "toplevel"
            && view_pid == target_pid
            && (expected_title.is_empty() || title == expected_title)
        {
            if let Some(id) = v.get("id").and_then(Value::as_u64) {
                return Some(id);
            }
        }
    }
    None
}

/// Pure helper that locates the mapped Wayfire toplevel view belonging to `pid`
/// (preferring a view whose title matches `expected_title`), returning `(view_id, minimized)`.
pub fn find_view_for_process(
    views: &[Value],
    pid: u32,
    expected_title: &str,
) -> Option<(u64, bool)> {
    let target_pid = pid as i64;
    let mut fallback: Option<(u64, bool)> = None;
    for v in views {
        let mapped = v.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        let view_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let view_pid = v.get("pid").and_then(Value::as_i64).unwrap_or(-1);
        if !mapped || view_type != "toplevel" || view_pid != target_pid {
            continue;
        }
        let Some(id) = v.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let minimized = v.get("minimized").and_then(Value::as_bool).unwrap_or(false);
        let title = v.get("title").and_then(Value::as_str).unwrap_or("");
        if expected_title.is_empty() || title == expected_title {
            return Some((id, minimized));
        }
        if fallback.is_none() {
            fallback = Some((id, minimized));
        }
    }
    fallback
}

/// Usable logical workarea of a Wayfire output (excluding panels/taskbars).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputWorkarea {
    pub output_id: Option<i64>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Server-side `pixdecor` chrome dimensions added around a GTK client surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowDecorationInsets {
    pub title_height: i32,
    pub border_size: i32,
    /// Invisible drop-shadow apron (`2 * shadow_radius`) included in Wayfire's floating
    /// `geometry` on all four sides when `pixdecor` uses `overlay_engine = rounded_corners`.
    pub shadow_margin: i32,
}

impl Default for WindowDecorationInsets {
    fn default() -> Self {
        Self {
            title_height: 38,
            border_size: 0,
            shadow_margin: 24,
        }
    }
}

/// Target centered, full-height initial window geometry in Wayland logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitialWindowGeometry {
    pub output_id: Option<i64>,
    /// Outer Wayfire window geometry in output workarea coordinates (including `pixdecor`
    /// titlebar, borders, and floating drop-shadow apron).
    pub outer_x: i32,
    pub outer_y: i32,
    pub outer_width: i32,
    pub outer_height: i32,
    /// GTK client content surface size (excluding `pixdecor` titlebar, borders, and shadow).
    pub client_width: i32,
    pub client_height: i32,
}

fn json_number_to_i32(v: Option<&Value>) -> Option<i32> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| n.round() as i32)
}

fn json_rect(obj: &Value) -> Option<(i32, i32, i32, i32)> {
    let x = json_number_to_i32(obj.get("x"))?;
    let y = json_number_to_i32(obj.get("y"))?;
    let w = json_number_to_i32(obj.get("width"))?;
    let h = json_number_to_i32(obj.get("height"))?;
    if w > 0 && h > 0 {
        Some((x, y, w, h))
    } else {
        None
    }
}

/// Parses Wayfire's `window-rules/get-focused-output` response into an [`OutputWorkarea`].
pub fn parse_focused_output_workarea(resp: &Value) -> Option<OutputWorkarea> {
    let info = resp.get("info").unwrap_or(resp);
    let output_id = info.get("id").and_then(Value::as_i64);
    let (x, y, width, height) = info
        .get("workarea")
        .and_then(json_rect)
        .or_else(|| info.get("geometry").and_then(json_rect))?;
    Some(OutputWorkarea {
        output_id,
        x,
        y,
        width,
        height,
    })
}

fn titlebar_mode_disables_titlebar(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "false" | "never" | "none" | "0" | "off"
    )
}

/// Parses `[pixdecor]` `titlebar`, `title_height`, `border_size`, `overlay_engine`, and
/// `shadow_radius` from `wayfire.ini`.
pub fn parse_pixdecor_insets_from_ini(ini_text: &str) -> WindowDecorationInsets {
    let defaults = WindowDecorationInsets::default();
    let titlebar_disabled = get_key(ini_text, "pixdecor", "titlebar")
        .is_some_and(|v| titlebar_mode_disables_titlebar(&v));
    let title_height = if titlebar_disabled {
        0
    } else {
        get_key(ini_text, "pixdecor", "title_height")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(defaults.title_height)
            .max(0)
    };
    let border_size = get_key(ini_text, "pixdecor", "border_size")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(defaults.border_size)
        .max(0);
    let rounded_engine = get_key(ini_text, "pixdecor", "overlay_engine")
        .map(|s| s.trim().eq_ignore_ascii_case("rounded_corners"))
        .unwrap_or(true);
    let shadow_margin = if rounded_engine {
        get_key(ini_text, "pixdecor", "shadow_radius")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|r| r.max(0).saturating_mul(2))
            .unwrap_or(defaults.shadow_margin)
    } else {
        0
    };
    WindowDecorationInsets {
        title_height,
        border_size,
        shadow_margin,
    }
}

/// Computes a centered, full-workarea-height window placement with the requested visible width.
///
/// Accounts for server-side `pixdecor` titlebar, border, and floating drop-shadow apron insets
/// so the visible window frame fills the full usable workarea height and exact desired width
/// without overflowing or leaving shadow-margin gaps around the screen edges.
pub fn compute_centered_full_height_geometry(
    workarea: OutputWorkarea,
    insets: WindowDecorationInsets,
    desired_visible_width: i32,
    min_client_width: i32,
    min_client_height: i32,
) -> InitialWindowGeometry {
    let work_w = workarea.width.max(1);
    let work_h = workarea.height.max(1);
    let border_x = insets.border_size.max(0).saturating_mul(2);
    let frame_chrome_y = insets.title_height.max(0).saturating_add(border_x);
    let shadow = insets.shadow_margin.max(0);

    let min_visible_w = min_client_width.max(1).saturating_add(border_x);
    let visible_width = desired_visible_width
        .max(min_visible_w)
        .min(work_w)
        .max(min_visible_w.min(work_w));
    let client_width = (visible_width - border_x)
        .max(min_client_width.min(work_w))
        .max(1);

    let visible_height = work_h;
    let client_height = (visible_height - frame_chrome_y)
        .max(min_client_height.min(work_h))
        .max(1);

    let visible_x = workarea.x + (work_w - visible_width) / 2;
    let visible_y = workarea.y + (work_h - visible_height) / 2;

    let outer_x = visible_x - shadow;
    let outer_y = visible_y - shadow;
    let outer_width = visible_width.saturating_add(shadow.saturating_mul(2));
    let outer_height = visible_height.saturating_add(shadow.saturating_mul(2));

    InitialWindowGeometry {
        output_id: workarea.output_id,
        outer_x,
        outer_y,
        outer_width,
        outer_height,
        client_width,
        client_height,
    }
}

/// Returns `true` if a Wayfire `window-rules/list-views` entry already matches `expected`
/// within `tolerance_px` and is floating (neither tiled nor fullscreen).
pub fn view_matches_geometry(
    view: &Value,
    expected: InitialWindowGeometry,
    tolerance_px: i32,
) -> bool {
    let Some((x, y, w, h)) = view.get("geometry").and_then(json_rect) else {
        return false;
    };
    if view
        .get("fullscreen")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return false;
    }
    if view.get("tiled-edges").and_then(Value::as_u64).unwrap_or(0) != 0 {
        return false;
    }
    if let Some(exp_output) = expected.output_id {
        if view.get("output-id").and_then(Value::as_i64) != Some(exp_output) {
            return false;
        }
    }
    let tol = tolerance_px.max(0);
    (x - expected.outer_x).abs() <= tol
        && (y - expected.outer_y).abs() <= tol
        && (w - expected.outer_width).abs() <= tol
        && (h - expected.outer_height).abs() <= tol
}

fn ipc_config_option_str(sock_path: &Path, option: &str) -> Option<String> {
    let resp = wayfire_ipc_call(
        sock_path,
        "wayfire/get-config-option",
        Some(json!({ "option": option })),
    )
    .ok()?;
    match resp.get("value")? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Queries the currently focused Wayfire output workarea and live `pixdecor` chrome insets,
/// falling back to `~/.config/wayfire.ini` for insets when Wayfire IPC is unavailable.
pub fn query_focused_output_workarea_and_insets(
    paths: &KansoPaths,
) -> (Option<OutputWorkarea>, WindowDecorationInsets) {
    let fallback_insets = fs::read_to_string(paths.wayfire_ini())
        .map(|s| parse_pixdecor_insets_from_ini(&s))
        .unwrap_or_default();

    let Some(sock) = discover_wayfire_socket() else {
        return (None, fallback_insets);
    };

    let workarea = wayfire_ipc_call(&sock, "window-rules/get-focused-output", None)
        .ok()
        .and_then(|resp| parse_focused_output_workarea(&resp));

    let titlebar_disabled = ipc_config_option_str(&sock, "pixdecor/titlebar")
        .is_some_and(|v| titlebar_mode_disables_titlebar(&v));
    let title_height = if titlebar_disabled {
        0
    } else {
        ipc_config_option_str(&sock, "pixdecor/title_height")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(fallback_insets.title_height)
            .max(0)
    };
    let border_size = ipc_config_option_str(&sock, "pixdecor/border_size")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(fallback_insets.border_size)
        .max(0);
    let rounded_engine = ipc_config_option_str(&sock, "pixdecor/overlay_engine")
        .map(|s| s.trim().eq_ignore_ascii_case("rounded_corners"))
        .unwrap_or(fallback_insets.shadow_margin > 0);
    let shadow_margin = if rounded_engine {
        ipc_config_option_str(&sock, "pixdecor/shadow_radius")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|r| r.max(0).saturating_mul(2))
            .unwrap_or(fallback_insets.shadow_margin)
    } else {
        0
    };

    (
        workarea,
        WindowDecorationInsets {
            title_height,
            border_size,
            shadow_margin,
        },
    )
}

/// Brings an existing Wayfire toplevel window belonging to `pid` to the foreground:
/// unminimizes it if minimized, optionally enforces `target_geom` via `window-rules/configure-view`
/// when Wayfire did not already place it there, and raises/focuses it.
pub fn present_and_position_process_view(
    pid: u32,
    expected_title: &str,
    target_geom: Option<InitialWindowGeometry>,
) -> io::Result<bool> {
    let Some(sock) = discover_wayfire_socket() else {
        return Ok(false);
    };
    let views_val = wayfire_ipc_call(&sock, "window-rules/list-views", None)?;
    let Some(views) = views_val.as_array() else {
        return Ok(false);
    };
    let Some((id, minimized)) = find_view_for_process(views, pid, expected_title) else {
        return Ok(false);
    };
    if minimized {
        let _ = wayfire_ipc_call(
            &sock,
            "wm-actions/set-minimized",
            Some(json!({ "view_id": id, "state": false })),
        );
    }
    if let Some(target) = target_geom {
        let matched = views
            .iter()
            .find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
            .is_some_and(|v| view_matches_geometry(v, target, 2));
        if !matched {
            let mut cfg_data = json!({
                "id": id,
                "geometry": {
                    "x": target.outer_x,
                    "y": target.outer_y,
                    "width": target.outer_width,
                    "height": target.outer_height,
                },
                "tiled-edges": 0,
            });
            if let Some(output_id) = target.output_id {
                cfg_data["output_id"] = json!(output_id);
            }
            let _ = wayfire_ipc_call(&sock, "window-rules/configure-view", Some(cfg_data));
        }
    }
    let _ = wayfire_ipc_call(&sock, "window-rules/focus-view", Some(json!({ "id": id })))?;
    Ok(true)
}

/// Brings an existing Wayfire toplevel window belonging to `pid` to the foreground:
/// unminimizes it if minimized, then raises and focuses it via Wayfire IPC.
pub fn present_process_view(pid: u32, expected_title: &str) -> io::Result<bool> {
    present_and_position_process_view(pid, expected_title, None)
}

/// Re-asserts Wayfire keyboard focus on this process's toplevel window ONLY if Wayfire
/// still considers it the active window (`activated == true`).
///
/// Prevents keyboard shortcuts from stopping after live `wayfire.ini` `[pixdecor]` reloads
/// or GTK3 popover dismissals while never stealing focus when the user switches to another app.
pub fn refocus_process_view_if_active(pid: u32, expected_title: &str) -> io::Result<bool> {
    let Some(sock) = discover_wayfire_socket() else {
        return Ok(false);
    };
    let views_val = wayfire_ipc_call(&sock, "window-rules/list-views", None)?;
    let Some(views) = views_val.as_array() else {
        return Ok(false);
    };
    let Some(id) = find_active_view_id_for_process(views, pid, expected_title) else {
        return Ok(false);
    };
    let _ = wayfire_ipc_call(&sock, "window-rules/focus-view", Some(json!({ "id": id })))?;
    Ok(true)
}

fn watcher_pid_file() -> Option<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(runtime.join("kanso-opacity-watcher.pid"))
}

fn is_opacity_watcher_running() -> bool {
    let Some(pid_path) = watcher_pid_file() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(&pid_path) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return false;
    };
    let cmdline_path = PathBuf::from(format!("/proc/{pid}/cmdline"));
    fs::read(&cmdline_path)
        .map(|bytes| String::from_utf8_lossy(&bytes).contains("watch-opacity"))
        .unwrap_or(false)
}

fn ensure_opacity_watcher_running() {
    if is_opacity_watcher_running() {
        return;
    }
    if crate::systemd_user::user_unit_exists("kanso-opacity-watcher.service")
        && crate::systemd_user::start_user_unit_resetting_limit("kanso-opacity-watcher.service")
    {
        return;
    }

    let bin = env::current_exe().unwrap_or_else(|_| PathBuf::from("kanso-settings"));
    let systemd_ok = Command::new("systemd-run")
        .args([
            "--user",
            "--collect",
            "--no-block",
            "--property=KillMode=process",
        ])
        .arg(&bin)
        .arg("watch-opacity")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if systemd_ok {
        return;
    }

    let _ = Command::new(bin)
        .arg("watch-opacity")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Event-driven Wayfire IPC watcher (`kanso-settings watch-opacity`) that blocks on the Wayfire
/// Unix socket (0% idle CPU) and keeps the currently focused window at 100% while applying
/// `window_opacity` to unfocused non-exempt windows on every focus/map/fullscreen change.
pub fn run_opacity_watcher(paths: &KansoPaths) -> io::Result<()> {
    if is_opacity_watcher_running() {
        return Ok(());
    }
    use kanso_wayfire_ipc::{State, Update};

    let pid_file = watcher_pid_file()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing XDG_RUNTIME_DIR"))?;
    let status_file = pid_file.with_file_name("kanso-opacity-watcher-wayfire.json");
    let pid = std::process::id();
    crate::fs_util::write_atomic(&pid_file, &format!("{pid}\n"))?;
    let mut last_state = None;
    let mut report = |state: &'static str| {
        if last_state != Some(state) {
            let status = json!({"pid": pid, "state": state});
            crate::fs_util::write_atomic(&status_file, &status.to_string())?;
            last_state = Some(state);
        }
        Ok(())
    };
    let mut active_socket = None;
    let result = kanso_wayfire_ipc::run(
        &["view-focused", "view-mapped", "view-fullscreen"],
        |snapshot| {
            let views = snapshot.query("window-rules/list-views", json!({}))?;
            Ok((snapshot.path().to_owned(), views))
        },
        |update| {
            let snapshot = match update {
                Update::State(state) => {
                    active_socket = None;
                    return report(state.as_str());
                }
                Update::Ready((sock, views)) => {
                    active_socket = Some(sock);
                    Some(views)
                }
                Update::Event(_) => None,
            };
            let sock = active_socket
                .as_ref()
                .ok_or_else(|| io::Error::other("missing Wayfire snapshot"))?;
            let initial = snapshot.is_some();
            match apply_view_opacity(sock, &load_acrylic_config(paths), snapshot)? {
                // A missing method doesn't invalidate the subscription.
                // Retry on the next view event, without polling while idle.
                OpacityUpdate::AlphaUnavailable => report("alpha-unavailable"),
                // An empty event batch cannot establish that alpha recovered.
                OpacityUpdate::NoTargets if !initial => Ok(()),
                _ => report(State::Ready.as_str()),
            }
        },
    );
    let _ = fs::remove_file(status_file);
    let _ = fs::remove_file(pid_file);
    result
}

/// Maps any RGB accent color to the closest `org.gnome.desktop.interface accent-color` enum value.
pub fn nearest_gnome_accent_color(color: RgbaColor) -> &'static str {
    let hsv = color.to_hsv();
    if hsv.s < 0.14 || hsv.v < 0.12 {
        return "slate";
    }
    let h = hsv.h.rem_euclid(360.0);
    if !(15.0..340.0).contains(&h) {
        "red"
    } else if h < 42.0 {
        "orange"
    } else if h < 72.0 {
        "yellow"
    } else if h < 162.0 {
        "green"
    } else if h < 200.0 {
        "teal"
    } else if h < 252.0 {
        "blue"
    } else if h < 302.0 {
        "purple"
    } else {
        "pink"
    }
}

/// Alternates between `Kanso-a{,-dark}` and `Kanso-b{,-dark}` so running GTK3/GTK4/Firefox apps
/// reload `tokens-*.css` and `gtk-{3.0,4.0}.css` immediately without flicker or restart.
pub fn next_kanso_gtk_theme(current_theme: &str, mode: ThemeMode) -> &'static str {
    let use_b = current_theme.trim().starts_with("Kanso-a");
    match (mode, use_b) {
        (ThemeMode::Dark, false) => "Kanso-a-dark",
        (ThemeMode::Dark, true) => "Kanso-b-dark",
        (ThemeMode::Light, false) => "Kanso-a",
        (ThemeMode::Light, true) => "Kanso-b",
    }
}

pub fn read_current_gtk_theme(paths: &KansoPaths) -> String {
    if paths.is_live_home() {
        if let Ok(output) = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
            .output()
        {
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout);
                let val = raw.trim().trim_matches(|c| c == '\'' || c == '"');
                if !val.is_empty() {
                    return val.to_string();
                }
            }
        }
    }
    if let Ok(ini) = fs::read_to_string(paths.gtk3_settings_ini()) {
        if let Some(val) = get_key(&ini, "Settings", "gtk-theme-name") {
            return val;
        }
    }
    String::new()
}

/// Ensures `~/.local/share/themes/Kanso-{a,b}{,-dark}` wrappers exist for live GTK3/GTK4 reloads.
pub fn ensure_kanso_gtk_themes(paths: &KansoPaths, dry_run: bool) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let themes_root = paths.user_themes_dir();
    for slot in ["a", "b"] {
        for (variant, is_dark) in [("dark", true), ("light", false)] {
            let name = if is_dark {
                format!("Kanso-{slot}-dark")
            } else {
                format!("Kanso-{slot}")
            };
            let icon_theme = if is_dark { "Kanso-Dark" } else { "Kanso-Light" };
            let tdir = themes_root.join(&name);
            let index_path = tdir.join("index.theme");
            let index_content = format!(
                "[Desktop Entry]\n\
Type=X-GNOME-Metatheme\n\
Name={name}\n\
Comment=Kanso OS Live-Reloading Acrylic GTK Theme ({variant}, slot {slot})\n\
Encoding=UTF-8\n\n\
[X-GNOME-Metatheme]\n\
GtkTheme={name}\n\
IconTheme={icon_theme}\n\
CursorTheme=phinger-cursors-dark\n"
            );
            if fs::read_to_string(&index_path).ok().as_deref() != Some(index_content.as_str()) {
                actions.push(write_or_plan(&index_path, &index_content, dry_run)?);
            }

            for gtk_ver in ["gtk-3.0", "gtk-4.0"] {
                let gdir = tdir.join(gtk_ver);
                let dark_css = format!(
                    "@import url(\"file:///usr/share/themes/adw-gtk3-dark/{gtk_ver}/gtk.css\");\n\
@import url(\"file:///etc/skel/.config/kanso/tokens-dark.css\");\n\
@import url(\"../../../../../.config/kanso/tokens-dark.css\");\n\
@import url(\"../../../../../.config/kanso/{gtk_ver}.css\");\n\
@import url(\"../../../../../.config/kanso/geometry.css\");\n"
                );
                let light_css = format!(
                    "@import url(\"file:///usr/share/themes/adw-gtk3/{gtk_ver}/gtk.css\");\n\
@import url(\"file:///etc/skel/.config/kanso/tokens-light.css\");\n\
@import url(\"../../../../../.config/kanso/tokens-light.css\");\n\
@import url(\"../../../../../.config/kanso/{gtk_ver}.css\");\n\
@import url(\"../../../../../.config/kanso/geometry.css\");\n"
                );
                let primary_css = if is_dark { &dark_css } else { &light_css };
                for (fname, content) in [("gtk.css", primary_css), ("gtk-dark.css", &dark_css)] {
                    let fpath = gdir.join(fname);
                    if fs::read_to_string(&fpath).ok().as_deref() != Some(content.as_str()) {
                        actions.push(write_or_plan(&fpath, content, dry_run)?);
                    }
                }
            }
        }
    }
    Ok(actions)
}

/// Formats an atomic `dconf load /org/gnome/desktop/interface/` patch updating
/// `accent-color` and `gtk-theme` in a single transaction without disturbing other keys.
pub fn format_dconf_interface_patch(gnome_accent: &str, gtk_theme: &str) -> String {
    format!("[/]\naccent-color='{gnome_accent}'\ngtk-theme='{gtk_theme}'\n")
}

/// Formats an atomic `dconf load /org/gnome/desktop/interface/` patch updating
/// `accent-color`, `icon-theme`, and `gtk-theme` in a single transaction.
pub fn format_dconf_interface_with_icons_patch(
    gnome_accent: &str,
    icon_theme: &str,
    gtk_theme: &str,
) -> String {
    format!(
        "[/]\naccent-color='{gnome_accent}'\nicon-theme='{icon_theme}'\ngtk-theme='{gtk_theme}'\n"
    )
}

/// Formats an atomic `dconf load /org/gnome/desktop/interface/` patch updating
/// `color-scheme`, `accent-color`, `icon-theme`, and `gtk-theme` in one transaction.
pub fn format_dconf_full_interface_patch(
    color_scheme: &str,
    gnome_accent: &str,
    icon_theme: &str,
    gtk_theme: &str,
) -> String {
    format!(
        "[/]\ncolor-scheme='{color_scheme}'\naccent-color='{gnome_accent}'\nicon-theme='{icon_theme}'\ngtk-theme='{gtk_theme}'\n"
    )
}

fn apply_dconf_patch(patch: &str) -> bool {
    let Ok(mut child) = Command::new("dconf")
        .args(["load", "/org/gnome/desktop/interface/"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(patch.as_bytes()).is_err() {
            let _ = child.wait();
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn apply_dconf_interface_batch(gnome_accent: &str, gtk_theme: &str) -> bool {
    apply_dconf_patch(&format_dconf_interface_patch(gnome_accent, gtk_theme))
}

fn apply_dconf_interface_with_icons_batch(
    gnome_accent: &str,
    icon_theme: &str,
    gtk_theme: &str,
) -> bool {
    apply_dconf_patch(&format_dconf_interface_with_icons_patch(
        gnome_accent,
        icon_theme,
        gtk_theme,
    ))
}

fn apply_dconf_full_interface_batch(
    color_scheme: &str,
    gnome_accent: &str,
    icon_theme: &str,
    gtk_theme: &str,
) -> bool {
    apply_dconf_patch(&format_dconf_full_interface_patch(
        color_scheme,
        gnome_accent,
        icon_theme,
        gtk_theme,
    ))
}

fn dispatch_shell_reloads_parallel(bins: &[&'static str]) {
    let mut children = Vec::with_capacity(bins.len());
    for &bin in bins {
        if let Ok(child) = Command::new(bin)
            .arg("reload")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            children.push(child);
        }
    }
    if children.is_empty() {
        return;
    }
    // Reap the short-lived one-shot IPC reloaders off the UI thread so the caller never blocks
    // and no zombie processes accumulate in long-running daemons like kanso-settings.
    let _ = std::thread::Builder::new()
        .name("kanso-reload-reaper".into())
        .spawn(move || {
            for mut child in children {
                let _ = child.wait();
            }
        });
}

/// Flips the active `Kanso-{a,b}{,-dark}` GTK theme slot and syncs GNOME `accent-color` so running
/// GTK3/GTK4/Firefox apps reload tokens/overlay CSS immediately without restarting.
pub fn reload_live_gtk_theme(
    paths: &KansoPaths,
    mode: ThemeMode,
    accent: RgbaColor,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = ensure_kanso_gtk_themes(paths, dry_run)?;
    let current = read_current_gtk_theme(paths);
    let next_theme = next_kanso_gtk_theme(&current, mode);
    let gnome_accent = nearest_gnome_accent_color(accent);

    let gtk_updates = BTreeMap::from([(
        "Settings".to_string(),
        BTreeMap::from([
            ("gtk-theme-name".to_string(), next_theme.to_string()),
            (
                "gtk-application-prefer-dark-theme".to_string(),
                "0".to_string(),
            ),
        ]),
    )]);
    for ini_path in [paths.gtk3_settings_ini(), paths.gtk4_settings_ini()] {
        if ini_path.is_file() {
            let text = fs::read_to_string(&ini_path)?;
            let updated = update_sections(&text, &gtk_updates, false);
            actions.push(write_or_plan(&ini_path, &updated, dry_run)?);
        }
    }

    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec gsettings set org.gnome.desktop.interface accent-color {gnome_accent}"
        ));
        actions.push(format!(
            "[DRY-RUN] exec gsettings set org.gnome.desktop.interface gtk-theme {next_theme}"
        ));
    } else if paths.is_live_home() && !apply_dconf_interface_batch(gnome_accent, next_theme) {
        let _ = Command::new("gsettings")
            .args([
                "set",
                "org.gnome.desktop.interface",
                "accent-color",
                gnome_accent,
            ])
            .status();
        let _ = Command::new("gsettings")
            .args([
                "set",
                "org.gnome.desktop.interface",
                "gtk-theme",
                next_theme,
            ])
            .status();
    }

    Ok(actions)
}

/// Switches Dark <-> Light mode atomically using the single Rust appearance pipeline,
/// preserving per-mode material, accent, tint, outline, bevel, and custom wallpapers.
pub fn switch_theme_mode(
    paths: &KansoPaths,
    mode: ThemeMode,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut cfg = load_acrylic_config(paths);
    cfg.mode = mode;
    apply_appearance_pipeline(paths, &cfg, true, dry_run)
}

/// Sets desktop wallpaper via `awww` and updates `hyprlock.conf` background path.
pub fn apply_wallpaper(
    paths: &KansoPaths,
    wallpaper: &Path,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let fit = crate::wallpaper::read_wallpaper_fit(paths);
    crate::wallpaper::apply_wallpaper_with_fit(paths, wallpaper, fit, dry_run)
}

pub fn parse_app_list_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn opaque_background_color_for_mode(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "0.086 0.086 0.086 1.000",
        ThemeMode::Light => "0.965 0.965 0.965 1.000",
    }
}

pub fn build_view_matcher(op: &str, apps: &[String]) -> String {
    let clean: Vec<String> = apps
        .iter()
        .map(|a| a.trim().replace('"', ""))
        .filter(|a| !a.is_empty())
        .collect();
    if clean.is_empty() {
        return "none".to_string();
    }
    clean
        .iter()
        .map(|a| format!("app_id {op} \"{a}\""))
        .collect::<Vec<_>>()
        .join(" | ")
}

pub fn build_window_rule(op: &str, apps: &[String], alpha: f64) -> Option<String> {
    let expr = build_view_matcher(op, apps);
    if expr == "none" {
        return None;
    }
    Some(format!("on created if ({expr}) then set alpha {alpha:.2}"))
}

fn parse_rule_app_ids(rule: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = rule;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        if let Some(end) = after.find('"') {
            let val = after[..end].trim();
            if !val.is_empty() {
                out.push(val.to_string());
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    out
}

fn parse_rule_alpha(rule: &str) -> Option<f64> {
    let idx = rule.rfind("alpha")?;
    rule[idx + "alpha".len()..]
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
}

pub fn read_token_color(css: &str, token_name: &str) -> Option<RgbaColor> {
    let needle = format!("@define-color {token_name}");
    for line in css.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&needle) {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let val = rest.trim().trim_end_matches(';').trim();
            if let Some(c) = RgbaColor::from_wayfire_str(val) {
                return Some(c);
            }
        }
    }
    None
}

/// Derives quantized `(bar_alpha, popover_alpha)` from a mode's `surface_opacity`.
///
/// Dark keeps `bar = popover = a` verbatim. Light applies a smooth, monotonic, endpoint-preserving
/// curve (`0 -> 0`, `1 -> 1`) so light frosted taskbars (`0.88` at `0.82`) and floating popovers
/// (`0.92` at `0.82`) retain legibility over dark windows and wallpapers without cliffs.
pub fn derived_token_alphas(mode: ThemeMode, bg_alpha: f64) -> (f64, f64) {
    let a = quantize_2dp(bg_alpha);
    if a >= 0.995 {
        return (1.00, 1.00);
    }
    if a <= 0.005 {
        return (0.00, 0.00);
    }
    match mode {
        ThemeMode::Dark => (a, a),
        ThemeMode::Light => {
            let bar = quantize_2dp(a + 0.40 * a * (1.0 - a));
            let pop = quantize_2dp(a + 0.65 * a * (1.0 - a));
            (bar, pop)
        }
    }
}

/// Updates `[%General]` opacity keys (using the same reduction for windows and menus) and
/// `[GeneralColors]` accent keys in a Kvantum `.kvconfig`.
pub fn sync_kvantum_theme_kvconfig(text: &str, reduce_pct: u32, accent: RgbaColor) -> String {
    sync_kvantum_theme_kvconfig_split(text, reduce_pct, reduce_pct, accent)
}

/// Updates `[%General]` opacity keys with independent window and menu opacity reductions
/// (clamped to Kvantum's `0..=90` translucent range) and `[GeneralColors]` accent keys.
pub fn sync_kvantum_theme_kvconfig_split(
    text: &str,
    window_reduce_pct: u32,
    menu_reduce_pct: u32,
    accent: RgbaColor,
) -> String {
    let win_clamped = window_reduce_pct.min(90);
    let menu_clamped = menu_reduce_pct.min(90);
    let translucent = if win_clamped > 0 || menu_clamped > 0 {
        "true"
    } else {
        "false"
    };
    let win_val = win_clamped.to_string();
    let menu_val = menu_clamped.to_string();
    let accent_hex = accent.to_hex();
    let accent_fg = accent.contrasting_fg_hex();

    let mut current_section = String::new();
    let mut seen_translucent = false;
    let mut seen_window = false;
    let mut seen_menu = false;
    let mut seen_highlight = false;
    let mut seen_highlight_text = false;
    let mut seen_link = false;
    let mut seen_progress_text = false;
    let mut out = Vec::new();

    let flush_general = |out: &mut Vec<String>,
                         seen_translucent: &mut bool,
                         seen_window: &mut bool,
                         seen_menu: &mut bool| {
        if !*seen_translucent {
            out.push(format!("translucent_windows={translucent}"));
            *seen_translucent = true;
        }
        if !*seen_window {
            out.push(format!("reduce_window_opacity={win_val}"));
            *seen_window = true;
        }
        if !*seen_menu {
            out.push(format!("reduce_menu_opacity={menu_val}"));
            *seen_menu = true;
        }
    };

    let flush_colors = |out: &mut Vec<String>,
                        seen_highlight: &mut bool,
                        seen_highlight_text: &mut bool,
                        seen_link: &mut bool,
                        seen_progress_text: &mut bool| {
        if !*seen_highlight {
            out.push(format!("highlight.color={accent_hex}"));
            *seen_highlight = true;
        }
        if !*seen_highlight_text {
            out.push(format!("highlight.text.color={accent_fg}"));
            *seen_highlight_text = true;
        }
        if !*seen_link {
            out.push(format!("link.color={accent_hex}"));
            *seen_link = true;
        }
        if !*seen_progress_text {
            out.push(format!("progress.indicator.text.color={accent_fg}"));
            *seen_progress_text = true;
        }
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if current_section == "[%General]" {
                flush_general(
                    &mut out,
                    &mut seen_translucent,
                    &mut seen_window,
                    &mut seen_menu,
                );
            } else if current_section == "[GeneralColors]" {
                flush_colors(
                    &mut out,
                    &mut seen_highlight,
                    &mut seen_highlight_text,
                    &mut seen_link,
                    &mut seen_progress_text,
                );
            }
            current_section = trimmed.to_string();
            out.push(line.to_string());
            continue;
        }
        if current_section == "[%General]" {
            if let Some((key, _)) = line.split_once('=') {
                match key.trim() {
                    "translucent_windows" => {
                        out.push(format!("translucent_windows={translucent}"));
                        seen_translucent = true;
                        continue;
                    }
                    "reduce_window_opacity" => {
                        out.push(format!("reduce_window_opacity={win_val}"));
                        seen_window = true;
                        continue;
                    }
                    "reduce_menu_opacity" => {
                        out.push(format!("reduce_menu_opacity={menu_val}"));
                        seen_menu = true;
                        continue;
                    }
                    _ => {}
                }
            }
        } else if current_section == "[GeneralColors]" {
            if let Some((key, _)) = line.split_once('=') {
                match key.trim() {
                    "highlight.color" => {
                        out.push(format!("highlight.color={accent_hex}"));
                        seen_highlight = true;
                        continue;
                    }
                    "highlight.text.color" => {
                        out.push(format!("highlight.text.color={accent_fg}"));
                        seen_highlight_text = true;
                        continue;
                    }
                    "link.color" => {
                        out.push(format!("link.color={accent_hex}"));
                        seen_link = true;
                        continue;
                    }
                    "progress.indicator.text.color" => {
                        out.push(format!("progress.indicator.text.color={accent_fg}"));
                        seen_progress_text = true;
                        continue;
                    }
                    _ => {}
                }
            }
        }
        out.push(line.to_string());
    }

    if current_section == "[%General]" {
        flush_general(
            &mut out,
            &mut seen_translucent,
            &mut seen_window,
            &mut seen_menu,
        );
    } else if current_section == "[GeneralColors]" {
        flush_colors(
            &mut out,
            &mut seen_highlight,
            &mut seen_highlight_text,
            &mut seen_link,
            &mut seen_progress_text,
        );
    }

    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

/// Updates `[%General]` opacity keys in a Kvantum `.kvconfig` while preserving `key=value` formatting.
pub fn sync_kvantum_opacity_kvconfig(text: &str, reduce_pct: u32) -> String {
    let translucent = if reduce_pct > 0 { "true" } else { "false" };
    let reduce_val = reduce_pct.min(100).to_string();
    let mut in_general = false;
    let mut seen_translucent = false;
    let mut seen_window = false;
    let mut seen_menu = false;
    let mut out = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_general {
                if !seen_translucent {
                    out.push(format!("translucent_windows={translucent}"));
                }
                if !seen_window {
                    out.push(format!("reduce_window_opacity={reduce_val}"));
                }
                if !seen_menu {
                    out.push(format!("reduce_menu_opacity={reduce_val}"));
                }
            }
            in_general = trimmed == "[%General]";
            out.push(line.to_string());
            continue;
        }
        if in_general {
            if let Some((key, _)) = line.split_once('=') {
                match key.trim() {
                    "translucent_windows" => {
                        out.push(format!("translucent_windows={translucent}"));
                        seen_translucent = true;
                        continue;
                    }
                    "reduce_window_opacity" => {
                        out.push(format!("reduce_window_opacity={reduce_val}"));
                        seen_window = true;
                        continue;
                    }
                    "reduce_menu_opacity" => {
                        out.push(format!("reduce_menu_opacity={reduce_val}"));
                        seen_menu = true;
                        continue;
                    }
                    _ => {}
                }
            }
        }
        out.push(line.to_string());
    }

    if in_general {
        if !seen_translucent {
            out.push(format!("translucent_windows={translucent}"));
        }
        if !seen_window {
            out.push(format!("reduce_window_opacity={reduce_val}"));
        }
        if !seen_menu {
            out.push(format!("reduce_menu_opacity={reduce_val}"));
        }
    }

    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

/// Synchronizes `hyprlock.conf` palette, Acrylic blur parameters, accent `check_color`,
/// and (on mode switches when using a built-in default or generated gradient wallpaper)
/// background `path`. Returns `(updated_text, swapped_default_wallpaper)`.
pub fn sync_hyprlock_conf(
    text: &str,
    cfg: &AcrylicConfig,
    paths: &KansoPaths,
    swap_default_wallpaper: bool,
) -> (String, bool) {
    let (updated, swapped) =
        sync_hyprlock_conf_with_target(text, cfg, paths, swap_default_wallpaper);
    (updated, swapped.is_some())
}

fn sync_hyprlock_conf_with_target(
    text: &str,
    cfg: &AcrylicConfig,
    paths: &KansoPaths,
    swap_default_wallpaper: bool,
) -> (String, Option<PathBuf>) {
    let default_dark = paths.default_wallpaper(true).display().to_string();
    let default_light = paths.default_wallpaper(false).display().to_string();
    let grad_dark = paths.gradient_wallpaper(true);
    let grad_light = paths.gradient_wallpaper(false);
    let grad_dark_str = grad_dark.display().to_string();
    let grad_light_str = grad_light.display().to_string();

    let mut current_wall = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("path") {
            if let Some((_, val)) = rest.split_once('=') {
                current_wall = val.trim().trim_matches('"').trim_matches('\'').to_string();
                break;
            }
        }
    }
    let is_grad_wall = current_wall == grad_dark_str
        || current_wall == grad_light_str
        || crate::wallpaper::is_gradient_wallpaper(paths, Path::new(&current_wall));
    let is_default_wall = current_wall.is_empty()
        || current_wall == default_dark
        || current_wall == default_light
        || current_wall == "/usr/share/backgrounds/kanso/kanso-dark.png"
        || current_wall == "/usr/share/backgrounds/kanso/kanso-light.png";

    let target_wall_path = if is_grad_wall {
        paths.gradient_wallpaper(cfg.mode == ThemeMode::Dark)
    } else {
        paths.default_wallpaper(cfg.mode == ThemeMode::Dark)
    };
    let target_wall = target_wall_path.display().to_string();
    let should_swap_wall = swap_default_wallpaper && (is_grad_wall || is_default_wall);

    let active_mat = *cfg.active_material();
    let bg_alpha = quantize_2dp(active_mat.surface_opacity);
    let (ar, ag, ab) = cfg.active_accent().to_rgb_u8();
    let (label_color, inner_color, outer_color, font_color, fail_color) = match cfg.mode {
        ThemeMode::Dark => {
            let ia = (0.62 + 0.20 * bg_alpha).clamp(0.62, 0.82);
            (
                "rgba(242, 242, 242, 0.95)".to_string(),
                format!("rgba(22, 22, 22, {ia:.2})"),
                "rgba(255, 255, 255, 0.16)".to_string(),
                "rgba(242, 242, 242, 0.96)".to_string(),
                "rgba(248, 113, 113, 0.90)".to_string(),
            )
        }
        ThemeMode::Light => {
            let (_, pop_alpha) = derived_token_alphas(ThemeMode::Light, bg_alpha);
            let ia = (pop_alpha - 0.04).clamp(0.72, 0.94);
            (
                "rgba(24, 24, 24, 0.95)".to_string(),
                format!("rgba(250, 250, 250, {ia:.2})"),
                "rgba(0, 0, 0, 0.20)".to_string(),
                "rgba(24, 24, 24, 0.96)".to_string(),
                "rgba(153, 27, 27, 0.90)".to_string(),
            )
        }
    };
    let check_color = format!("rgba({ar}, {ag}, {ab}, 0.90)");
    let blur_passes = active_mat.kawase_iterations.clamp(0, 6).to_string();
    let noise_val = format!("{:.3}", active_mat.noise_strength.clamp(0.0, 0.2));
    let contrast_val = format!("{:.2}", active_mat.contrast.clamp(0.5, 2.0));
    let vibrancy_val = format!("{:.2}", active_mat.vibrancy.clamp(-1.0, 2.0));

    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let replaced = if let Some((k, _)) = trimmed.split_once('=') {
            match k.trim() {
                "path" if should_swap_wall => Some(format!("{indent}path = {target_wall}")),
                "blur_passes" => Some(format!("{indent}blur_passes = {blur_passes}")),
                "noise" => Some(format!("{indent}noise = {noise_val}")),
                "contrast" => Some(format!("{indent}contrast = {contrast_val}")),
                "vibrancy" => Some(format!("{indent}vibrancy = {vibrancy_val}")),
                "color" => Some(format!("{indent}color = {label_color}")),
                "inner_color" => Some(format!("{indent}inner_color = {inner_color}")),
                "outer_color" => Some(format!("{indent}outer_color = {outer_color}")),
                "font_color" => Some(format!("{indent}font_color = {font_color}")),
                "check_color" => Some(format!("{indent}check_color = {check_color}")),
                "fail_color" => Some(format!("{indent}fail_color = {fail_color}")),
                _ => None,
            }
        } else {
            None
        };
        out.push(replaced.unwrap_or_else(|| line.to_string()));
    }

    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    (
        rendered,
        if should_swap_wall {
            Some(target_wall_path)
        } else {
            None
        },
    )
}

/// Renders the default Acrylic design tokens CSS for `mode` directly from
/// [`AcrylicConfig::kanso_default`], avoiding duplicated fallback token strings in UI crates.
pub fn render_default_tokens_css(mode: ThemeMode) -> String {
    let cfg = AcrylicConfig::kanso_default(mode);
    let mat = cfg.active_material();
    let bg_alpha = quantize_2dp(mat.surface_opacity);
    let inner_alpha = quantize_2dp(mat.inner_surface_opacity);
    let (bar_alpha, popover_alpha) = derived_token_alphas(mode, bg_alpha);
    let outline = if cfg.outline_enabled {
        cfg.active_outline()
    } else {
        cfg.active_outline().with_alpha(0.0)
    };
    let bevel = if cfg.bevel_enabled {
        cfg.active_bevel()
    } else {
        cfg.active_bevel().with_alpha(0.0)
    };
    render_tokens_css_with_all_chrome(
        mode,
        bg_alpha,
        inner_alpha,
        bar_alpha,
        popover_alpha,
        cfg.active_accent(),
        outline,
        cfg.effective_shell_outline_for_mode(mode),
        bevel,
        inactive_bevel_for_mode(mode, bevel),
    )
}

pub fn render_tokens_css(
    mode: ThemeMode,
    bg_alpha: f64,
    inner_alpha: f64,
    bar_alpha: f64,
    popover_alpha: f64,
    accent: RgbaColor,
) -> String {
    let (outline, bevel) = match mode {
        ThemeMode::Dark => (DEFAULT_OUTLINE_DARK, DEFAULT_BEVEL_DARK),
        ThemeMode::Light => (DEFAULT_OUTLINE_LIGHT, DEFAULT_BEVEL_LIGHT),
    };
    render_tokens_css_with_chrome(
        mode,
        bg_alpha,
        inner_alpha,
        bar_alpha,
        popover_alpha,
        accent,
        outline,
        bevel,
        inactive_bevel_for_mode(mode, bevel),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_tokens_css_with_chrome(
    mode: ThemeMode,
    bg_alpha: f64,
    inner_alpha: f64,
    bar_alpha: f64,
    popover_alpha: f64,
    accent: RgbaColor,
    outline: RgbaColor,
    top_bevel: RgbaColor,
    top_bevel_inactive: RgbaColor,
) -> String {
    let shell_outline = match mode {
        ThemeMode::Dark => DEFAULT_SHELL_OUTLINE_DARK,
        ThemeMode::Light => DEFAULT_SHELL_OUTLINE_LIGHT,
    };
    render_tokens_css_with_all_chrome(
        mode,
        bg_alpha,
        inner_alpha,
        bar_alpha,
        popover_alpha,
        accent,
        outline,
        shell_outline,
        top_bevel,
        top_bevel_inactive,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_tokens_css_with_all_chrome(
    mode: ThemeMode,
    bg_alpha: f64,
    inner_alpha: f64,
    bar_alpha: f64,
    popover_alpha: f64,
    accent: RgbaColor,
    outline: RgbaColor,
    shell_outline: RgbaColor,
    top_bevel: RgbaColor,
    top_bevel_inactive: RgbaColor,
) -> String {
    let (ar, ag, ab) = accent.to_rgb_u8();
    let accent_hex = accent.to_hex();
    let accent_fg = accent.contrasting_fg_hex();
    let accent_text = accent_text_hex_for_mode(mode, accent);
    let bg_a = quantize_2dp(bg_alpha);
    let in_a = quantize_2dp(inner_alpha);
    let bar_a = quantize_2dp(bar_alpha);
    let pop_a = quantize_2dp(popover_alpha);
    let (or, og, ob) = outline.to_rgb_u8();
    let oa = outline.a.clamp(0.0, 1.0);
    let (sr, sg, sb) = shell_outline.to_rgb_u8();
    let sa = shell_outline.a.clamp(0.0, 1.0);
    let (br, bg, bb) = top_bevel.to_rgb_u8();
    let ba = top_bevel.a.clamp(0.0, 1.0);
    let (bir, big, bib) = top_bevel_inactive.to_rgb_u8();
    let bia = top_bevel_inactive.a.clamp(0.0, 1.0);

    match mode {
        ThemeMode::Dark => format!(
            "/* Kanso OS — Shared Dark Acrylic Design Tokens (Default, Pure Neutral Grayscale)\n\
 * Imported by gtk-3.0/gtk.css, gtk-4.0/gtk.css, sfwbar, and native Kanso shell components.\n\
 * Managed atomically by kanso-settings.\n\
 */\n\
\n\
@define-color kanso_bg           rgba(22, 22, 22, {bg_a:.2});\n\
@define-color kanso_bg_elevated  rgba(32, 32, 32, {in_a:.2});\n\
@define-color kanso_bg_popover   rgba(28, 28, 28, {pop_a:.2});\n\
@define-color kanso_bg_menu      mix(@kanso_bg_popover, alpha(@kanso_bg_popover, 2), 0.4);\n\
@define-color kanso_bg_bar       rgba(22, 22, 22, {bar_a:.2});\n\
@define-color kanso_border       rgba(255, 255, 255, 0.11);\n\
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);\n\
@define-color kanso_outline      rgba({or}, {og}, {ob}, {oa:.2});\n\
@define-color kanso_shell_outline rgba({sr}, {sg}, {sb}, {sa:.2});\n\
@define-color kanso_top_bevel          rgba({br}, {bg}, {bb}, {ba:.2});\n\
@define-color kanso_top_bevel_inactive rgba({bir}, {big}, {bib}, {bia:.2});\n\
@define-color kanso_hover        rgba(255, 255, 255, 0.09);\n\
@define-color kanso_active       rgba({ar}, {ag}, {ab}, 0.24);\n\
@define-color kanso_accent       {accent_hex};\n\
@define-color kanso_accent_fg    {accent_fg};\n\
@define-color kanso_fg           #f2f2f2;\n\
@define-color kanso_fg_muted     #a6a6a6;\n\
@define-color kanso_urgent       #f87171;\n\
\n\
/* Semantic interactive, surface & contrast tokens (zero inline alpha stacking) */\n\
@define-color kanso_fg_disabled           #777777;\n\
@define-color kanso_accent_text           {accent_text};\n\
@define-color kanso_bg_recessed           rgba(0, 0, 0, 0.12);\n\
@define-color kanso_control_bg            rgba(255, 255, 255, 0.045);\n\
@define-color kanso_pressed               rgba(255, 255, 255, 0.14);\n\
@define-color kanso_subtle_hover          rgba(255, 255, 255, 0.035);\n\
@define-color kanso_subtle_border         rgba(255, 255, 255, 0.050);\n\
@define-color kanso_control_edge          #a6a6a6;\n\
@define-color kanso_focus_ring            #f2f2f2;\n\
@define-color kanso_bar_indicator         #a6a6a6;\n\
@define-color kanso_tab_selected          rgba(255, 255, 255, 0.105);\n\
@define-color kanso_tab_selected_inactive rgba(255, 255, 255, 0.076);\n\
@define-color kanso_shadow                rgba(0, 0, 0, 0.30);\n\
@define-color kanso_accent_subtle         rgba({ar}, {ag}, {ab}, 0.10);\n\
@define-color kanso_accent_hover          rgba({ar}, {ag}, {ab}, 0.30);\n\
@define-color kanso_accent_edge           rgba({ar}, {ag}, {ab}, 0.55);\n\
@define-color kanso_urgent_subtle         rgba(248, 113, 113, 0.14);\n\
@define-color kanso_urgent_hover          rgba(248, 113, 113, 0.22);\n\
@define-color kanso_urgent_edge           rgba(248, 113, 113, 0.55);\n\
@define-color kanso_close_hover           #be123c;\n\
@define-color kanso_close_pressed         #9f1239;\n\
@define-color kanso_close_fg              #ffffff;\n\
\n\
/* Thunar selection and hover stay neutral for every accent */\n\
@define-color kanso_thunar_selected_bg          alpha(@kanso_focus_ring, 0.22);\n\
@define-color kanso_thunar_selected_hover_bg    alpha(@kanso_focus_ring, 0.25);\n\
@define-color kanso_thunar_selected_bg_backdrop alpha(@kanso_focus_ring, 0.14);\n\
@define-color kanso_thunar_hover_bg             alpha(@kanso_focus_ring, 0.10);\n\
@define-color kanso_thunar_hover_bg_backdrop    alpha(@kanso_focus_ring, 0.06);\n\
@define-color kanso_thunar_highlight_alpha          rgba(0, 0, 0, 0.25);\n\
@define-color kanso_thunar_highlight_alpha_backdrop rgba(0, 0, 0, 0.16);\n\
\n\
/* Pure neutral grayscale overrides for adw-gtk3-dark & GTK4 window surfaces */\n\
@define-color window_bg_color              #1c1c1c;\n\
@define-color window_fg_color              #f2f2f2;\n\
@define-color view_bg_color                #181818;\n\
@define-color view_fg_color                #f2f2f2;\n\
@define-color headerbar_bg_color           #161616;\n\
@define-color headerbar_fg_color           #f2f2f2;\n\
@define-color headerbar_shade_color        rgba(0, 0, 0, 0.36);\n\
@define-color headerbar_darker_shade_color rgba(0, 0, 0, 0.85);\n\
@define-color sidebar_bg_color             #242424;\n\
@define-color sidebar_fg_color             #f2f2f2;\n\
@define-color sidebar_backdrop_color       #1e1e1e;\n\
@define-color sidebar_shade_color          rgba(0, 0, 0, 0.25);\n\
@define-color sidebar_border_color         rgba(0, 0, 0, 0.36);\n\
@define-color card_bg_color                rgba(255, 255, 255, 0.08);\n\
@define-color card_shade_color             rgba(0, 0, 0, 0.36);\n\
@define-color dialog_bg_color              #282828;\n\
@define-color popover_bg_color             #282828;\n\
@define-color popover_shade_color          rgba(0, 0, 0, 0.25);\n\
@define-color thumbnail_bg_color           #2e2e2e;\n\
@define-color shade_color                  rgba(0, 0, 0, 0.25);\n\
@define-color scrollbar_outline_color      rgba(0, 0, 0, 0.90);\n\
\n\
/* Unified Accent Color binding for sliders, switches, buttons, and selections */\n\
@define-color accent_bg_color                   @kanso_accent;\n\
@define-color accent_color                      @kanso_accent;\n\
@define-color accent_fg_color                   @kanso_accent_fg;\n\
@define-color theme_selected_bg_color           @kanso_accent;\n\
@define-color theme_selected_fg_color           @kanso_accent_fg;\n\
@define-color theme_unfocused_selected_bg_color @kanso_accent;\n\
@define-color theme_unfocused_selected_fg_color @kanso_accent_fg;\n"
        ),
        ThemeMode::Light => format!(
            "/* Kanso OS — Shared Light Acrylic Design Tokens (Pure Neutral Grayscale)\n\
 * Imported by gtk-3.0/gtk.css, gtk-4.0/gtk.css, sfwbar, and native Kanso shell components.\n\
 * Managed atomically by kanso-settings.\n\
 */\n\
\n\
@define-color kanso_bg           rgba(246, 246, 246, {bg_a:.2});\n\
@define-color kanso_bg_elevated  rgba(255, 255, 255, {in_a:.2});\n\
@define-color kanso_bg_popover   rgba(250, 250, 250, {pop_a:.2});\n\
@define-color kanso_bg_menu      mix(@kanso_bg_popover, alpha(@kanso_bg_popover, 2), 0.4);\n\
@define-color kanso_bg_bar       rgba(246, 246, 246, {bar_a:.2});\n\
@define-color kanso_border       rgba(0, 0, 0, 0.16);\n\
@define-color kanso_border_hi    rgba(0, 0, 0, 0.26);\n\
@define-color kanso_outline      rgba({or}, {og}, {ob}, {oa:.2});\n\
@define-color kanso_shell_outline rgba({sr}, {sg}, {sb}, {sa:.2});\n\
@define-color kanso_top_bevel          rgba({br}, {bg}, {bb}, {ba:.2});\n\
@define-color kanso_top_bevel_inactive rgba({bir}, {big}, {bib}, {bia:.2});\n\
@define-color kanso_hover        rgba(0, 0, 0, 0.08);\n\
@define-color kanso_active       rgba({ar}, {ag}, {ab}, 0.15);\n\
@define-color kanso_accent       {accent_hex};\n\
@define-color kanso_accent_fg    {accent_fg};\n\
@define-color kanso_fg           #181818;\n\
@define-color kanso_fg_muted     #484848;\n\
@define-color kanso_urgent       #991b1b;\n\
\n\
/* Semantic interactive, surface & contrast tokens (zero inline alpha stacking) */\n\
@define-color kanso_fg_disabled           #6e6e6e;\n\
@define-color kanso_accent_text           {accent_text};\n\
@define-color kanso_bg_recessed           rgba(0, 0, 0, 0.04);\n\
@define-color kanso_control_bg            rgba(0, 0, 0, 0.045);\n\
@define-color kanso_pressed               rgba(0, 0, 0, 0.14);\n\
@define-color kanso_subtle_hover          rgba(0, 0, 0, 0.055);\n\
@define-color kanso_subtle_border         rgba(0, 0, 0, 0.090);\n\
@define-color kanso_control_edge          #666666;\n\
@define-color kanso_focus_ring            #404040;\n\
@define-color kanso_bar_indicator         #525252;\n\
@define-color kanso_tab_selected          rgba(255, 255, 255, 0.55);\n\
@define-color kanso_tab_selected_inactive rgba(255, 255, 255, 0.30);\n\
@define-color kanso_shadow                rgba(0, 0, 0, 0.18);\n\
@define-color kanso_accent_subtle         rgba({ar}, {ag}, {ab}, 0.08);\n\
@define-color kanso_accent_hover          rgba({ar}, {ag}, {ab}, 0.24);\n\
@define-color kanso_accent_edge           rgba({ar}, {ag}, {ab}, 0.65);\n\
@define-color kanso_urgent_subtle         rgba(153, 27, 27, 0.10);\n\
@define-color kanso_urgent_hover          rgba(153, 27, 27, 0.18);\n\
@define-color kanso_urgent_edge           rgba(153, 27, 27, 0.65);\n\
@define-color kanso_close_hover           #be123c;\n\
@define-color kanso_close_pressed         #9f1239;\n\
@define-color kanso_close_fg              #ffffff;\n\
\n\
/* Thunar selection and hover stay neutral for every accent */\n\
@define-color kanso_thunar_selected_bg          alpha(@kanso_focus_ring, 0.14);\n\
@define-color kanso_thunar_selected_hover_bg    alpha(@kanso_focus_ring, 0.18);\n\
@define-color kanso_thunar_selected_bg_backdrop alpha(@kanso_focus_ring, 0.10);\n\
@define-color kanso_thunar_hover_bg             alpha(@kanso_focus_ring, 0.08);\n\
@define-color kanso_thunar_hover_bg_backdrop    alpha(@kanso_focus_ring, 0.05);\n\
@define-color kanso_thunar_highlight_alpha          rgba(0, 0, 0, 0.18);\n\
@define-color kanso_thunar_highlight_alpha_backdrop rgba(0, 0, 0, 0.12);\n\
\n\
/* Pure neutral grayscale overrides for adw-gtk3 & GTK4 light window surfaces */\n\
@define-color window_bg_color              #f6f6f6;\n\
@define-color window_fg_color              #181818;\n\
@define-color view_bg_color                #ffffff;\n\
@define-color view_fg_color                #181818;\n\
@define-color headerbar_bg_color           #f6f6f6;\n\
@define-color headerbar_fg_color           #181818;\n\
@define-color headerbar_border_color       rgba(0, 0, 0, 0.16);\n\
@define-color headerbar_shade_color        rgba(0, 0, 0, 0.10);\n\
@define-color headerbar_darker_shade_color rgba(0, 0, 0, 0.14);\n\
@define-color sidebar_bg_color             #f2f2f2;\n\
@define-color sidebar_fg_color             #181818;\n\
@define-color sidebar_backdrop_color       #f6f6f6;\n\
@define-color sidebar_shade_color          rgba(0, 0, 0, 0.07);\n\
@define-color sidebar_border_color         rgba(0, 0, 0, 0.16);\n\
@define-color card_bg_color                #ffffff;\n\
@define-color card_shade_color             rgba(0, 0, 0, 0.07);\n\
@define-color dialog_bg_color              #f6f6f6;\n\
@define-color popover_bg_color             #fafafa;\n\
@define-color popover_shade_color          rgba(0, 0, 0, 0.07);\n\
@define-color thumbnail_bg_color           #ffffff;\n\
@define-color shade_color                  rgba(0, 0, 0, 0.07);\n\
@define-color scrollbar_outline_color      rgba(0, 0, 0, 0.26);\n\
\n\
/* Unified Accent Color binding for sliders, switches, buttons, and selections */\n\
@define-color accent_bg_color                   @kanso_accent;\n\
@define-color accent_color                      @kanso_accent;\n\
@define-color accent_fg_color                   @kanso_accent_fg;\n\
@define-color theme_selected_bg_color           @kanso_accent;\n\
@define-color theme_selected_fg_color           @kanso_accent_fg;\n\
@define-color theme_unfocused_selected_bg_color @kanso_accent;\n\
@define-color theme_unfocused_selected_fg_color @kanso_accent_fg;\n"
        ),
    }
}

pub fn read_token_alpha(css: &str, token_name: &str) -> Option<f64> {
    let needle = format!("@define-color {token_name}");
    for line in css.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&needle) {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let start = rest.find("rgba(")? + "rgba(".len();
            let end = rest[start..].find(')')? + start;
            let parts: Vec<&str> = rest[start..end].split(',').collect();
            if parts.len() == 4 {
                return parts[3].trim().parse::<f64>().ok();
            }
        }
    }
    None
}

pub fn set_token_alpha(css: &str, token_name: &str, alpha: f64) -> String {
    let needle = format!("@define-color {token_name}");
    let mut out = Vec::new();
    for line in css.lines() {
        let trimmed = line.trim();
        let replaced = trimmed.strip_prefix(&needle).and_then(|rest| {
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            let rgba_pos = line.find("rgba(")?;
            let inner_start = rgba_pos + "rgba(".len();
            let inner_end = line[inner_start..].find(')')? + inner_start;
            let parts: Vec<&str> = line[inner_start..inner_end].split(',').collect();
            if parts.len() != 4 {
                return None;
            }
            let new_rgba = format!(
                "{}, {}, {}, {:.2}",
                parts[0].trim(),
                parts[1].trim(),
                parts[2].trim(),
                alpha.clamp(0.0, 1.0)
            );
            Some(format!(
                "{}{}{}",
                &line[..inner_start],
                new_rgba,
                &line[inner_end..]
            ))
        });
        out.push(replaced.unwrap_or_else(|| line.to_string()));
    }
    let mut res = out.join("\n");
    if !res.ends_with('\n') {
        res.push('\n');
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn roundtrip_wayfire_color_float_and_hex() {
        let c = RgbaColor::from_wayfire_str("0.078 0.086 0.118 1.0").unwrap();
        assert_eq!(c.to_hex(), "#14161e");
        let from_hex = RgbaColor::from_wayfire_str("#14161eff").unwrap();
        assert!((from_hex.r - 0.078).abs() < 0.01);
        assert!((from_hex.a - 1.0).abs() < 0.01);
    }

    #[test]
    fn parses_flexible_hex_codes_and_rejects_invalid_inputs() {
        assert_eq!(
            RgbaColor::from_hex_str("#3584e4").unwrap().to_rgb_u8(),
            (53, 132, 228)
        );
        assert_eq!(
            RgbaColor::from_hex_str("  3584E4 ").unwrap().to_rgb_u8(),
            (53, 132, 228)
        );
        assert_eq!(
            RgbaColor::from_hex_str("#f0a").unwrap().to_rgb_u8(),
            (255, 0, 170)
        );
        assert_eq!(
            RgbaColor::from_hex_str("abc").unwrap().to_rgb_u8(),
            (170, 187, 204)
        );
        let with_alpha = RgbaColor::from_hex_str("#11223380").unwrap();
        assert_eq!(with_alpha.to_rgb_u8(), (0x11, 0x22, 0x33));
        assert!((with_alpha.a - (0x80 as f64 / 255.0)).abs() < 1e-4);

        assert!(RgbaColor::from_hex_str("").is_none());
        assert!(RgbaColor::from_hex_str("#12").is_none());
        assert!(RgbaColor::from_hex_str("#12345").is_none());
        assert!(RgbaColor::from_hex_str("#zzzzzz").is_none());
        assert!(RgbaColor::from_hex_str("#🔥12345").is_none());
    }

    #[test]
    fn roundtrip_rgb_and_hsv_across_all_sectors_and_neutrals() {
        let samples = [
            (255, 0, 0, 0.0, 1.0, 1.0),
            (255, 255, 0, 60.0, 1.0, 1.0),
            (0, 255, 0, 120.0, 1.0, 1.0),
            (0, 255, 255, 180.0, 1.0, 1.0),
            (0, 0, 255, 240.0, 1.0, 1.0),
            (255, 0, 255, 300.0, 1.0, 1.0),
            (0, 0, 0, 0.0, 0.0, 0.0),
            (255, 255, 255, 0.0, 0.0, 1.0),
            (128, 128, 128, 0.0, 0.0, 128.0 / 255.0),
        ];
        for (r, g, b, exp_h, exp_s, exp_v) in samples {
            let col = RgbaColor::from_rgb_u8(r, g, b);
            let hsv = col.to_hsv();
            assert!(
                (hsv.h - exp_h).abs() < 1e-6,
                "hue mismatch for ({r},{g},{b})"
            );
            assert!(
                (hsv.s - exp_s).abs() < 1e-6,
                "sat mismatch for ({r},{g},{b})"
            );
            assert!(
                (hsv.v - exp_v).abs() < 1e-6,
                "val mismatch for ({r},{g},{b})"
            );
            let back = hsv.to_rgba();
            assert_eq!(back.to_rgb_u8(), (r, g, b));
        }

        // Arbitrary accent colors roundtrip accurately
        for hex in [
            "#3584e4", "#2ec27e", "#9141ac", "#e01b24", "#e5a50a", "#1f8a70",
        ] {
            let col = RgbaColor::from_hex_str(hex).unwrap();
            let back = col.to_hsv().to_rgba();
            assert_eq!(back.to_hex(), hex);
        }

        // Hue wrapping at 360 and negative angles
        assert_eq!(
            RgbaColor::from_hsv(360.0, 1.0, 1.0).to_rgb_u8(),
            (255, 0, 0)
        );
        assert_eq!(
            RgbaColor::from_hsv(-60.0, 1.0, 1.0).to_rgb_u8(),
            (255, 0, 255)
        );
    }

    #[test]
    fn opacity_distinguishes_unavailable_alpha_and_closed_views_from_errors() {
        let missing = json!({"error": "No such method found!", "method": SET_ALPHA});
        assert_eq!(
            alpha_reply(&missing, 4).unwrap(),
            OpacityUpdate::AlphaUnavailable
        );
        for error in [
            "No view with id=4",
            r#"Error during execution of the handler for method "wf/alpha/set-view-alpha": No view with id=4"#,
        ] {
            let reply = json!({"error": error});
            assert_eq!(alpha_reply(&reply, 4).unwrap(), OpacityUpdate::NoTargets);
            assert!(alpha_reply(&reply, 5).is_err());
        }
        for reply in [
            json!({"error": "No such method found!", "method": "other"}),
            json!({"error": "invalid alpha", "result": "ok"}),
            json!({"error": "No view with id=40"}),
            json!({}),
        ] {
            assert!(alpha_reply(&reply, 4).is_err());
        }
    }

    #[test]
    fn focused_window_always_stays_opaque_and_defaults_have_shadow_12() {
        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert_eq!(cfg.shadow_radius, 12);
        assert_eq!(cfg.shadow_offset_y, 72);
        assert!((cfg.active_material().kawase_offset - 3.00).abs() < 1e-6);
        assert_eq!(cfg.active_material().kawase_iterations, 2);
        assert_eq!(cfg.active_material().kawase_degrade, 4);
        assert!((cfg.active_material().noise_strength - 0.020).abs() < 1e-6);
        assert!((cfg.active_material().surface_opacity - 0.50).abs() < 1e-6);
        assert!((cfg.active_material().inner_surface_opacity - 0.35).abs() < 1e-6);
        let light_def = AcrylicConfig::kanso_default(ThemeMode::Light);
        assert!((light_def.active_material().surface_opacity - 0.82).abs() < 1e-6);
        assert!((light_def.active_material().inner_surface_opacity - 0.55).abs() < 1e-6);
        assert_eq!(cfg.detect_preset(), Some(AcrylicPreset::Standard));

        cfg.window_opacity = 0.75;
        assert_eq!(cfg.detect_preset(), None);

        // Focused (activated) window always stays 100% opaque
        assert!((compute_view_target_alpha(&cfg, true, false, "thunar") - 1.0).abs() < 1e-6);
        // Unfocused regular window takes window_opacity
        assert!((compute_view_target_alpha(&cfg, false, false, "thunar") - 0.75).abs() < 1e-6);
        // Unfocused exempt app (case-insensitive substring) stays 100%
        assert!((compute_view_target_alpha(&cfg, false, false, "Firefox") - 1.0).abs() < 1e-6);
        // Unfocused fullscreen window stays 100%
        assert!((compute_view_target_alpha(&cfg, false, true, "thunar") - 1.0).abs() < 1e-6);

        // Translucent Electron rules use exact app_id matching (case-insensitive) so generic
        // "code" does not accidentally make unrelated apps like T3 Code translucent.
        cfg.window_opacity = 1.00;
        assert!((compute_view_target_alpha(&cfg, false, false, "code") - 0.90).abs() < 1e-6);
        assert!((compute_view_target_alpha(&cfg, false, false, "code-oss") - 0.90).abs() < 1e-6);
        assert!((compute_view_target_alpha(&cfg, false, false, "Discord") - 0.90).abs() < 1e-6);
        assert!(
            (compute_view_target_alpha(&cfg, false, false, "com.t3tools.T3Code") - 1.0).abs()
                < 1e-6
        );
        assert!((compute_view_target_alpha(&cfg, false, false, "t3code") - 1.0).abs() < 1e-6);
        assert_eq!(
            build_window_rule("is", &cfg.translucent_apps, 0.90).as_deref(),
            Some(
                "on created if (app_id is \"code\" | app_id is \"code-oss\" | app_id is \"discord\" | app_id is \"obsidian\") then set alpha 0.90"
            )
        );
    }

    #[test]
    fn vivid_preset_removed_and_performance_is_fully_opaque() {
        assert!(AcrylicPreset::parse("vivid").is_none());
        assert_eq!(
            AcrylicPreset::parse("performance"),
            Some(AcrylicPreset::Performance)
        );

        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        cfg.window_opacity = 0.80;
        cfg.active_material_mut().inner_surface_opacity = 0.50;
        cfg.apply_preset(AcrylicPreset::Performance);
        assert_eq!(cfg.detect_preset(), Some(AcrylicPreset::Performance));
        assert!((cfg.window_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.active_material().surface_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.active_material().inner_surface_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.translucent_app_alpha - 1.0).abs() < 1e-6);
        assert_eq!(cfg.active_material().kawase_iterations, 0);
        assert!((cfg.active_material().noise_strength - 0.0).abs() < 1e-6);
        assert!((cfg.active_tint().a - 0.0).abs() < 1e-6);
        // Performance in Dark mode MUST NOT disturb Light mode's blur or material!
        assert_eq!(cfg.material_light, DEFAULT_MATERIAL_LIGHT);
        assert_eq!(cfg.tint_light, DEFAULT_TINT_LIGHT);
    }

    #[test]
    fn acrylic_enables_pixdecor_overlay_engine_and_persists_inner_and_unfocused_opacity() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.foot_theme_dark().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[blur]\nmethod = kawase\nkawase_offset = 1.7\nnoise_strength = 0.022\n\n[pixdecor]\noverlay_engine = none\nrounded_corner_radius = 10\nborder_size = 2\nshadow_radius = 4\nfg_color = 0.102 0.114 0.157 0.85\nbg_color = 0.071 0.078 0.110 0.74\n",
        )
        .unwrap();
        fs::write(
            paths.tokens_dark_css(),
            "@define-color kanso_bg rgba(20, 22, 30, 0.78);\n@define-color kanso_bg_elevated rgba(28, 31, 42, 0.74);\n@define-color kanso_bg_bar rgba(16, 18, 25, 0.76);\n@define-color kanso_bg_popover rgba(24, 27, 36, 0.88);\n",
        )
        .unwrap();
        fs::write(
            paths.foot_theme_dark(),
            "[colors-dark]\nalpha=0.84\nbackground=14161e\n",
        )
        .unwrap();

        let mut cfg = load_acrylic_config(&paths);
        cfg.corner_radius = 14;
        cfg.shadow_radius = 6;
        cfg.shadow_offset_y = -35;
        cfg.window_opacity = 0.82;
        cfg.active_material_mut().inner_surface_opacity = 0.45;
        cfg.set_active_accent(RgbaColor::from_wayfire_str("#2ec27e").unwrap());
        cfg.opaque_apps = vec!["mpv".into(), "steam".into()];

        let dry = apply_acrylic_config(&paths, &cfg, true).unwrap();
        assert!(dry.iter().all(|a| a.starts_with("[DRY-RUN]")));
        assert_eq!(
            get_key(
                &fs::read_to_string(paths.wayfire_ini()).unwrap(),
                "pixdecor",
                "overlay_engine"
            )
            .as_deref(),
            Some("none")
        );

        let applied = apply_acrylic_config(&paths, &cfg, false).unwrap();
        assert!(applied.iter().any(|a| a.starts_with("[UPDATED]")));

        let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf, "pixdecor", "overlay_engine").as_deref(),
            Some("rounded_corners")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "border_size").as_deref(),
            Some("0")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "outline_width").as_deref(),
            Some("1.0")
        );

        let reloaded = load_acrylic_config(&paths);
        assert_eq!(reloaded.corner_radius, 14);
        assert_eq!(reloaded.shadow_radius, 6);
        assert_eq!(reloaded.shadow_offset_y, -35);
        assert!((reloaded.window_opacity - 0.82).abs() < 1e-4);
        assert!((reloaded.active_material().inner_surface_opacity - 0.45).abs() < 1e-4);
        assert_eq!(reloaded.active_accent().to_hex(), "#2ec27e");
        assert_eq!(reloaded.opaque_apps, vec!["mpv", "steam"]);

        // Confirm window surfaces and pixdecor chrome are pure neutral grayscale (R == G == B)
        // and that pixdecor fg_color/bg_color are premultiplied to match @kanso_bg seamlessly.
        let fg_applied =
            RgbaColor::from_wayfire_str(&get_key(&wf, "pixdecor", "fg_color").unwrap()).unwrap();
        let bg_applied =
            RgbaColor::from_wayfire_str(&get_key(&wf, "pixdecor", "bg_color").unwrap()).unwrap();
        assert!((fg_applied.r - fg_applied.g).abs() < 1e-4);
        assert!((fg_applied.g - fg_applied.b).abs() < 1e-4);
        assert_eq!(fg_applied, bg_applied);
        let expected_dark_premul = (22.0 / 255.0) * cfg.active_material().surface_opacity;
        assert!((fg_applied.r - expected_dark_premul).abs() < 1e-3);
        assert!((fg_applied.a - cfg.active_material().surface_opacity).abs() < 1e-3);
        let css_applied = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(css_applied.contains("rgba(22, 22, 22,"));
        assert!(
            css_applied.contains("@define-color accent_bg_color                   @kanso_accent;")
        );

        // Light mode also premultiplies rgba(246, 246, 246, light_surface_opacity) for pixdecor
        let mut light_cfg = cfg.clone();
        light_cfg.mode = ThemeMode::Light;
        light_cfg.active_material_mut().surface_opacity = 0.82;
        apply_acrylic_config(&paths, &light_cfg, false).unwrap();
        let wf_light = fs::read_to_string(paths.wayfire_ini()).unwrap();
        let fg_light =
            RgbaColor::from_wayfire_str(&get_key(&wf_light, "pixdecor", "fg_color").unwrap())
                .unwrap();
        let bg_light =
            RgbaColor::from_wayfire_str(&get_key(&wf_light, "pixdecor", "bg_color").unwrap())
                .unwrap();
        assert_eq!(fg_light, bg_light);
        assert!((fg_light.r - (246.0 / 255.0) * 0.82).abs() < 1e-3);
        assert!((fg_light.a - 0.82).abs() < 1e-3);

        // Applying Performance removes all transparency across CSS tokens, pixdecor, foot, and unfocused window opacity
        cfg.apply_preset(AcrylicPreset::Performance);
        cfg.corner_radius = 0;
        cfg.shadow_radius = 0;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let wf_perf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        // Top bevel & outline keep overlay_engine enabled even when corners/shadow are 0.
        assert_eq!(
            get_key(&wf_perf, "pixdecor", "overlay_engine").as_deref(),
            Some("rounded_corners")
        );
        assert_eq!(
            get_key(&wf_perf, "pixdecor", "outline_width").as_deref(),
            Some("1.0")
        );
        let fg = RgbaColor::from_wayfire_str(&get_key(&wf_perf, "pixdecor", "fg_color").unwrap())
            .unwrap();
        assert!((fg.a - 1.0).abs() < 1e-4);

        let css_perf = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!((read_token_alpha(&css_perf, "kanso_bg").unwrap() - 1.0).abs() < 1e-4);
        assert!((read_token_alpha(&css_perf, "kanso_bg_elevated").unwrap() - 1.0).abs() < 1e-4);
        assert!((read_token_alpha(&css_perf, "kanso_bg_bar").unwrap() - 1.0).abs() < 1e-4);

        let foot_perf = fs::read_to_string(paths.foot_theme_dark()).unwrap();
        assert_eq!(
            get_key(&foot_perf, "colors-dark", "alpha").as_deref(),
            Some("1.00")
        );
    }

    #[test]
    fn finds_active_wayfire_view_for_process_without_stealing_other_windows() {
        let views = vec![
            json!({
                "id": 10,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "activated": false,
                "title": "Kanso Settings"
            }),
            json!({
                "id": 20,
                "pid": 9999,
                "type": "toplevel",
                "mapped": true,
                "activated": true,
                "title": "Firefox"
            }),
        ];
        // Must return None when another app is activated
        assert_eq!(
            find_active_view_id_for_process(&views, 1234, "Kanso Settings"),
            None
        );

        let active_views = vec![
            json!({
                "id": 10,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "activated": true,
                "title": "Kanso Settings"
            }),
            json!({
                "id": 11,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "activated": false,
                "title": "Pick a Color"
            }),
        ];
        assert_eq!(
            find_active_view_id_for_process(&active_views, 1234, "Kanso Settings"),
            Some(10)
        );
        // Must not steal focus when a child dialog of the same PID is activated instead
        let dialog_active = vec![
            json!({
                "id": 10,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "activated": false,
                "title": "Kanso Settings"
            }),
            json!({
                "id": 11,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "activated": true,
                "title": "Pick a Color"
            }),
        ];
        assert_eq!(
            find_active_view_id_for_process(&dialog_active, 1234, "Kanso Settings"),
            None
        );
    }

    #[test]
    fn finds_existing_wayfire_view_for_process_even_when_unfocused_or_minimized() {
        let views = vec![
            json!({
                "id": 9,
                "pid": 1234,
                "type": "toplevel",
                "mapped": false,
                "minimized": false,
                "title": "Kanso Settings"
            }),
            json!({
                "id": 11,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "minimized": false,
                "title": "Pick a Color"
            }),
            json!({
                "id": 10,
                "pid": 1234,
                "type": "toplevel",
                "mapped": true,
                "minimized": true,
                "activated": false,
                "title": "Kanso Settings"
            }),
            json!({
                "id": 20,
                "pid": 9999,
                "type": "toplevel",
                "mapped": true,
                "minimized": false,
                "activated": true,
                "title": "Firefox"
            }),
        ];

        // Prefers the exact matching title even if another toplevel for the same PID comes first
        assert_eq!(
            find_view_for_process(&views, 1234, "Kanso Settings"),
            Some((10, true))
        );
        // Falls back to another mapped toplevel for the same PID if title differs
        assert_eq!(
            find_view_for_process(&views, 1234, "Other Title"),
            Some((11, false))
        );
        // Returns None for a PID with no mapped toplevel views
        assert_eq!(find_view_for_process(&views, 4242, "Kanso Settings"), None);
    }

    #[test]
    fn adaptive_accent_presets_match_table_and_contrast() {
        let expected = [
            (
                AccentPreset::Cobalt,
                "Cobalt",
                "#2563EB",
                "#ffffff",
                "#4499FF",
                "#141414",
            ),
            (
                AccentPreset::Ice,
                "Ice",
                "#0891B2",
                "#141414",
                "#65CCC4",
                "#141414",
            ),
            (
                AccentPreset::Sage,
                "Sage",
                "#0D9488",
                "#141414",
                "#94EA99",
                "#141414",
            ),
            (
                AccentPreset::Iris,
                "Iris",
                "#6D28D9",
                "#ffffff",
                "#E79AD4",
                "#141414",
            ),
            (
                AccentPreset::Rose,
                "Rose",
                "#E11D48",
                "#ffffff",
                "#ED1F4D",
                "#141414",
            ),
            (
                AccentPreset::Amber,
                "Amber",
                "#D97706",
                "#141414",
                "#F3D791",
                "#141414",
            ),
            (
                AccentPreset::Copper,
                "Copper",
                "#C2410C",
                "#ffffff",
                "#BE8660",
                "#141414",
            ),
            (
                AccentPreset::Graphite,
                "Graphite",
                "#3F3F46",
                "#ffffff",
                "#E4E4E7",
                "#141414",
            ),
        ];
        assert_eq!(AccentPreset::ALL.len(), expected.len());
        for (preset, name, light_hex, light_fg, dark_hex, dark_fg) in expected {
            assert_eq!(preset.name(), name);
            assert_eq!(preset.light_hex(), light_hex);
            assert_eq!(preset.dark_hex(), dark_hex);
            assert_eq!(preset.light_color().to_hex_upper(), light_hex);
            assert_eq!(preset.dark_color().to_hex_upper(), dark_hex);
            assert_eq!(AccentPreset::parse(name), Some(preset));
            assert_eq!(
                AccentPreset::from_pair(preset.dark_color(), preset.light_color()),
                Some(preset)
            );
            assert_eq!(preset.light_color().contrasting_fg_hex(), light_fg);
            assert_eq!(preset.dark_color().contrasting_fg_hex(), dark_fg);
        }

        // Default is Graphite adaptive pair
        let dark_def = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert_eq!(dark_def.active_accent().to_hex_upper(), "#E4E4E7");
        assert_eq!(dark_def.accent_light.to_hex_upper(), "#3F3F46");
        assert_eq!(
            dark_def.active_accent_preset(),
            Some(AccentPreset::Graphite)
        );
        assert!(!dark_def.accent_same_for_both);

        let light_def = AcrylicConfig::kanso_default(ThemeMode::Light);
        assert_eq!(light_def.active_accent().to_hex_upper(), "#3F3F46");
        assert_eq!(light_def.accent_dark.to_hex_upper(), "#E4E4E7");
        assert_eq!(
            light_def.active_accent_preset(),
            Some(AccentPreset::Graphite)
        );
        assert_eq!(AccentPreset::parse("default"), Some(AccentPreset::Graphite));
    }

    #[test]
    fn dual_theme_accents_persist_separately_and_support_sync_toggle() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\nmethod = kawase\n").unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_tokens_css(ThemeMode::Dark, 0.50, 0.40, 0.48, 0.60, DEFAULT_ACCENT_DARK),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_tokens_css(
                ThemeMode::Light,
                0.50,
                0.40,
                0.48,
                0.60,
                DEFAULT_ACCENT_LIGHT,
            ),
        )
        .unwrap();

        // 1. Selecting an adaptive preset writes distinct dark & light shades
        let mut cfg = load_acrylic_config(&paths);
        cfg.apply_accent_preset(AccentPreset::Sage);
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let reloaded_dark = load_acrylic_config(&paths);
        assert_eq!(reloaded_dark.active_accent().to_hex_upper(), "#94EA99");
        assert_eq!(reloaded_dark.accent_light.to_hex_upper(), "#0D9488");
        assert_eq!(
            reloaded_dark.active_accent_preset(),
            Some(AccentPreset::Sage)
        );
        assert!(!reloaded_dark.accent_same_for_both);

        // Switching theme-state to light automatically surfaces the light shade
        fs::write(paths.theme_state(), "light\n").unwrap();
        let reloaded_light = load_acrylic_config(&paths);
        assert_eq!(reloaded_light.active_accent().to_hex_upper(), "#0D9488");
        assert_eq!(
            reloaded_light.active_accent_preset(),
            Some(AccentPreset::Sage)
        );

        // 2. Custom color with same_for_both=false modifies ONLY the active theme (Light)
        let mut cfg_light = reloaded_light;
        cfg_light.set_active_accent(RgbaColor::from_hex_str("#ff4499").unwrap());
        apply_acrylic_config(&paths, &cfg_light, false).unwrap();

        let check_light = load_acrylic_config(&paths);
        assert_eq!(check_light.active_accent().to_hex_upper(), "#FF4499");
        assert_eq!(check_light.accent_dark.to_hex_upper(), "#94EA99");
        assert_eq!(check_light.active_accent_preset(), None);

        // Dark mode still holds its own accent (#94EA99)
        fs::write(paths.theme_state(), "dark\n").unwrap();
        let check_dark = load_acrylic_config(&paths);
        assert_eq!(check_dark.active_accent().to_hex_upper(), "#94EA99");
        assert_eq!(check_dark.accent_light.to_hex_upper(), "#FF4499");

        // 3. Turning same_for_both=true syncs both themes to current active color & persists toggle
        let mut cfg_sync = check_dark;
        cfg_sync.set_active_accent(RgbaColor::from_hex_str("#12ab34").unwrap());
        cfg_sync.set_accent_same_for_both(true);
        apply_acrylic_config(&paths, &cfg_sync, false).unwrap();

        let synced_dark = load_acrylic_config(&paths);
        assert!(synced_dark.accent_same_for_both);
        assert_eq!(synced_dark.accent_dark.to_hex_upper(), "#12AB34");
        assert_eq!(synced_dark.accent_light.to_hex_upper(), "#12AB34");
        assert_eq!(synced_dark.active_accent_preset(), None);

        // Updating color while same_for_both=true updates BOTH light and dark
        let mut synced_edit = synced_dark;
        synced_edit.set_active_accent(RgbaColor::from_hex_str("#abcdef").unwrap());
        apply_acrylic_config(&paths, &synced_edit, false).unwrap();

        fs::write(paths.theme_state(), "light\n").unwrap();
        let synced_light = load_acrylic_config(&paths);
        assert!(synced_light.accent_same_for_both);
        assert_eq!(synced_light.active_accent().to_hex_upper(), "#ABCDEF");
        assert_eq!(synced_light.accent_dark.to_hex_upper(), "#ABCDEF");
    }

    #[test]
    fn default_corner_radius_is_20_and_clamps_to_20() {
        assert_eq!(
            AcrylicConfig::kanso_default(ThemeMode::Dark).corner_radius,
            20
        );
        assert_eq!(
            AcrylicConfig::kanso_default(ThemeMode::Light).corner_radius,
            20
        );

        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.foot_theme_dark().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();

        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        cfg.corner_radius = 48;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        assert_eq!(load_acrylic_config(&paths).corner_radius, 20);

        // Out-of-range values already in wayfire.ini are also clamped on load.
        fs::write(
            paths.wayfire_ini(),
            "[pixdecor]\nrounded_corner_radius = 32\n",
        )
        .unwrap();
        assert_eq!(load_acrylic_config(&paths).corner_radius, 20);
    }

    #[test]
    fn kvantum_opacity_syncs_from_surface_opacity_and_opaque_preset() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.tokens_dark_css(), "").unwrap();
        fs::write(paths.tokens_light_css(), "").unwrap();

        for (dark, name) in [(true, "KansoAcrylicDark"), (false, "KansoAcrylicLight")] {
            let sys_dir = paths.kvantum_system_theme_dir(dark);
            fs::create_dir_all(&sys_dir).unwrap();
            fs::write(
                sys_dir.join(format!("{name}.kvconfig")),
                "[%General]\ntranslucent_windows=true\nreduce_window_opacity=50\nreduce_menu_opacity=50\n\n[Menu]\nframe.top=10\n",
            )
            .unwrap();
            fs::write(sys_dir.join(format!("{name}.svg")), "<svg/>\n").unwrap();
        }

        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        cfg.active_material_mut().surface_opacity = 0.70;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let dark_kv = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(true)
                .join("KansoAcrylicDark.kvconfig"),
        )
        .unwrap();
        assert!(dark_kv.contains("translucent_windows=true\n"));
        assert!(dark_kv.contains("reduce_window_opacity=30\n"));
        assert!(dark_kv.contains("reduce_menu_opacity=18\n"));
        assert!(dark_kv.contains("[Menu]\nframe.top=10\n"));
        assert!(paths
            .kvantum_user_theme_dir(true)
            .join("KansoAcrylicDark.svg")
            .exists());

        // Light Kvantum uses Light's own split reductions (18 window / 5 menu at default 0.82/0.952)
        let light_kv = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(false)
                .join("KansoAcrylicLight.kvconfig"),
        )
        .unwrap();
        assert!(light_kv.contains("translucent_windows=true\n"));
        assert!(light_kv.contains("reduce_window_opacity=18\n"));
        assert!(light_kv.contains("reduce_menu_opacity=5\n"));

        // Performance in Dark makes Dark Kvantum opaque while leaving Light Kvantum untouched
        cfg.apply_preset(AcrylicPreset::Performance);
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let opaque_dark_kv = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(true)
                .join("KansoAcrylicDark.kvconfig"),
        )
        .unwrap();
        assert!(opaque_dark_kv.contains("translucent_windows=false\n"));
        assert!(opaque_dark_kv.contains("reduce_window_opacity=0\n"));
        assert!(opaque_dark_kv.contains("reduce_menu_opacity=0\n"));
        let light_kv_after = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(false)
                .join("KansoAcrylicLight.kvconfig"),
        )
        .unwrap();
        assert!(light_kv_after.contains("reduce_window_opacity=18\n"));
        assert!(light_kv_after.contains("reduce_menu_opacity=5\n"));
    }

    #[test]
    fn pixdecor_1px_outline_colors_follow_dark_and_light_modes() {
        assert!((FIXED_OUTLINE_WIDTH - 1.0).abs() < 1e-6);

        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.foot_theme_dark().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.tokens_dark_css(), "").unwrap();
        fs::write(paths.tokens_light_css(), "").unwrap();

        let dark_cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        apply_acrylic_config(&paths, &dark_cfg, false).unwrap();
        let wf_dark = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "border_size").as_deref(),
            Some("0")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "outline_width").as_deref(),
            Some("1.0")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.160")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "inactive_outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.090")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.150")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "inactive_top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.067")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.480")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "inactive_shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.280")
        );
        assert_eq!(
            get_key(&wf_dark, "pixdecor", "shadow_vertical_bias").as_deref(),
            Some("1.0")
        );
        let dark_tokens = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_tokens.contains("@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);"));
        assert!(dark_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.16);"));
        assert!(dark_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);"));
        assert!(dark_tokens
            .contains("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.07);"));

        let light_cfg = AcrylicConfig::kanso_default(ThemeMode::Light);
        apply_acrylic_config(&paths, &light_cfg, false).unwrap();
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(
            light_tokens.contains("@define-color kanso_bg_popover   rgba(250, 250, 250, 0.92);")
        );
        assert!(light_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.20);"));
        let wf_light = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_light, "pixdecor", "outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.200")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.110")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.780")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.420")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.260")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.150")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "shadow_vertical_bias").as_deref(),
            Some("1.0")
        );
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.78);"));
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.42);"));
    }

    #[test]
    fn thunar_selection_stays_neutral_with_a_custom_accent() {
        let accent = RgbaColor::from_hex_str("#ff0077").unwrap();
        for (mode, stock) in [
            (
                ThemeMode::Dark,
                include_str!("../../../../../configs/skel/.config/kanso/tokens-dark.css"),
            ),
            (
                ThemeMode::Light,
                include_str!("../../../../../configs/skel/.config/kanso/tokens-light.css"),
            ),
        ] {
            let css = render_tokens_css(mode, 0.5, 0.4, 0.5, 0.6, accent);
            assert_eq!(read_token_color(&css, "kanso_accent").unwrap(), accent);
            let (r, g, b) = read_token_color(&css, "kanso_focus_ring")
                .unwrap()
                .to_rgb_u8();
            assert_eq!((r, g), (g, b));
            for role in [
                "selected_bg",
                "selected_hover_bg",
                "selected_bg_backdrop",
                "hover_bg",
                "hover_bg_backdrop",
            ] {
                let prefix = format!("@define-color kanso_thunar_{role} ");
                let line = css.lines().find(|s| s.starts_with(&prefix)).unwrap();
                assert!(line.contains("alpha(@kanso_focus_ring, "), "{line}");
                assert!(stock.lines().any(|s| s == line), "{line}");
            }
        }
    }

    #[test]
    fn render_default_tokens_css_matches_kanso_default() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let cfg = AcrylicConfig::kanso_default(mode);
            let mat = cfg.active_material();
            let (exp_bar, exp_pop) = derived_token_alphas(mode, mat.surface_opacity);
            let css = render_default_tokens_css(mode);
            assert!(
                (read_token_alpha(&css, "kanso_bg").unwrap() - mat.surface_opacity).abs() < 1e-4
            );
            assert!((read_token_alpha(&css, "kanso_bg_bar").unwrap() - exp_bar).abs() < 1e-4);
            assert!((read_token_alpha(&css, "kanso_bg_popover").unwrap() - exp_pop).abs() < 1e-4);
            let expected_bar = match mode {
                ThemeMode::Dark => "@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);",
                ThemeMode::Light => "@define-color kanso_bg_bar       rgba(246, 246, 246, 0.88);",
            };
            assert!(css.contains(expected_bar));
            assert!(
                (read_token_alpha(&css, "kanso_bg_elevated").unwrap() - mat.inner_surface_opacity)
                    .abs()
                    < 1e-4
            );
            assert_eq!(
                read_token_color(&css, "kanso_accent").unwrap().to_hex(),
                cfg.active_accent().to_hex()
            );
        }
    }

    #[test]
    fn default_acrylic_settings_match_standard_preset() {
        let dark = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert!((dark.active_material().kawase_offset - 3.00).abs() < 1e-6);
        assert_eq!(dark.active_material().kawase_iterations, 2);
        assert_eq!(dark.active_material().kawase_degrade, 4);
        assert_eq!(
            dark.active_tint().with_alpha(1.0).to_wayfire_str(),
            "0.000 0.000 0.000 1.000"
        );
        assert!((dark.active_tint().a - 0.00).abs() < 1e-6);
        assert!((dark.active_material().noise_strength - 0.020).abs() < 1e-6);
        assert_eq!(dark.active_accent_preset(), Some(AccentPreset::Graphite));
        assert_eq!(dark.detect_preset(), Some(AcrylicPreset::Standard));

        let light = AcrylicConfig::kanso_default(ThemeMode::Light);
        assert!((light.active_material().kawase_offset - 2.00).abs() < 1e-6);
        assert_eq!(light.active_material().kawase_iterations, 2);
        assert_eq!(light.active_material().kawase_degrade, 4);
        assert_eq!(
            light.active_tint().with_alpha(1.0).to_wayfire_str(),
            "1.000 1.000 1.000 1.000"
        );
        assert!((light.active_tint().a - 0.06).abs() < 1e-6);
        assert!((light.active_material().noise_strength - 0.015).abs() < 1e-6);
        assert!((light.active_material().vibrancy - 0.12).abs() < 1e-6);
        assert!((light.active_material().contrast - 0.96).abs() < 1e-6);
        assert_eq!(light.active_accent_preset(), Some(AccentPreset::Graphite));
        assert_eq!(light.detect_preset(), Some(AcrylicPreset::Standard));
    }

    #[test]
    fn surface_opacity_allows_zero_percent_end_to_end() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.foot_theme_dark().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.tokens_dark_css(), "").unwrap();
        fs::write(paths.tokens_light_css(), "").unwrap();
        fs::write(paths.foot_theme_dark(), "[colors-dark]\nalpha=0.50\n").unwrap();

        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        cfg.active_material_mut().surface_opacity = 0.0;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let reloaded = load_acrylic_config(&paths);
        assert!((reloaded.active_material().surface_opacity - 0.0).abs() < 1e-6);
        assert!((reloaded.material_light.surface_opacity - 0.82).abs() < 1e-6);

        let dark_tokens = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!((read_token_alpha(&dark_tokens, "kanso_bg").unwrap() - 0.0).abs() < 1e-4);
        assert!((read_token_alpha(&dark_tokens, "kanso_bg_bar").unwrap() - 0.0).abs() < 1e-4);
        assert!((read_token_alpha(&dark_tokens, "kanso_bg_popover").unwrap() - 0.0).abs() < 1e-4);

        let foot_dark = fs::read_to_string(paths.foot_theme_dark()).unwrap();
        assert_eq!(
            get_key(&foot_dark, "colors-dark", "alpha").as_deref(),
            Some("0.00")
        );
    }

    #[test]
    fn parses_wayfire_focused_output_workarea_and_pixdecor_insets() {
        let ipc_resp = json!({
            "result": "ok",
            "info": {
                "id": 1,
                "name": "HDMI-A-2",
                "geometry": { "x": 0.0, "y": 0.0, "width": 1920.0, "height": 1080.0 },
                "workarea": { "x": 0.0, "y": 0.0, "width": 1866.0, "height": 1080.0 }
            }
        });
        assert_eq!(
            parse_focused_output_workarea(&ipc_resp),
            Some(OutputWorkarea {
                output_id: Some(1),
                x: 0,
                y: 0,
                width: 1866,
                height: 1080,
            })
        );

        let ini = "[pixdecor]\noverlay_engine = rounded_corners\ntitlebar = always\ntitle_height = 42\nborder_size = 2\nshadow_radius = 12\n";
        assert_eq!(
            parse_pixdecor_insets_from_ini(ini),
            WindowDecorationInsets {
                title_height: 42,
                border_size: 2,
                shadow_margin: 24,
            }
        );

        let ini_no_title = "[pixdecor]\noverlay_engine = none\ntitlebar = never\ntitle_height = 38\nborder_size = 0\nshadow_radius = 12\n";
        assert_eq!(
            parse_pixdecor_insets_from_ini(ini_no_title),
            WindowDecorationInsets {
                title_height: 0,
                border_size: 0,
                shadow_margin: 0,
            }
        );
    }

    #[test]
    fn computes_centered_full_height_geometry_across_aspect_ratios_and_taskbar_edges() {
        let insets = WindowDecorationInsets {
            title_height: 38,
            border_size: 0,
            shadow_margin: 24,
        };

        // 16:9 1080p with right-edge 54px taskbar -> visible (461, 0, 944, 1080),
        // outer with 24px shadow apron = (437, -24, 992, 1128), client = (944, 1042).
        let g_1080_right = compute_centered_full_height_geometry(
            OutputWorkarea {
                output_id: Some(1),
                x: 0,
                y: 0,
                width: 1866,
                height: 1080,
            },
            insets,
            944,
            820,
            560,
        );
        assert_eq!(g_1080_right.outer_x, 437);
        assert_eq!(g_1080_right.outer_y, -24);
        assert_eq!(g_1080_right.outer_width, 992);
        assert_eq!(g_1080_right.outer_height, 1128);
        assert_eq!(g_1080_right.client_width, 944);
        assert_eq!(g_1080_right.client_height, 1042);

        // 16:9 1080p with top-edge 54px taskbar -> visible starts at y=54, outer_y = 54 - 24 = 30
        let g_1080_top = compute_centered_full_height_geometry(
            OutputWorkarea {
                output_id: Some(1),
                x: 0,
                y: 54,
                width: 1920,
                height: 1026,
            },
            insets,
            944,
            820,
            560,
        );
        assert_eq!(g_1080_top.outer_x, 464);
        assert_eq!(g_1080_top.outer_y, 30);
        assert_eq!(g_1080_top.outer_width, 992);
        assert_eq!(g_1080_top.outer_height, 1074);
        assert_eq!(g_1080_top.client_height, 988);

        // 21:9 ultrawide 1440p with shadow_radius=0 -> visible == outer (1248, 0, 944, 1440)
        let g_ultrawide = compute_centered_full_height_geometry(
            OutputWorkarea {
                output_id: Some(2),
                x: 0,
                y: 0,
                width: 3440,
                height: 1440,
            },
            WindowDecorationInsets {
                title_height: 38,
                border_size: 0,
                shadow_margin: 0,
            },
            944,
            820,
            560,
        );
        assert_eq!(g_ultrawide.outer_x, 1248);
        assert_eq!(g_ultrawide.outer_y, 0);
        assert_eq!(g_ultrawide.outer_width, 944);
        assert_eq!(g_ultrawide.outer_height, 1440);
        assert_eq!(g_ultrawide.client_width, 944);
        assert_eq!(g_ultrawide.client_height, 1402);

        // Narrow portrait screen (800x1280) -> clamps visible width gracefully to 800
        let g_narrow = compute_centered_full_height_geometry(
            OutputWorkarea {
                output_id: Some(3),
                x: 0,
                y: 0,
                width: 800,
                height: 1280,
            },
            insets,
            944,
            820,
            560,
        );
        assert_eq!(g_narrow.outer_x, -24);
        assert_eq!(g_narrow.outer_width, 848);
        assert_eq!(g_narrow.outer_height, 1328);
        assert_eq!(g_narrow.client_width, 800);
        assert_eq!(g_narrow.client_height, 1242);
    }

    #[test]
    fn view_matches_geometry_detects_mismatched_position_tiling_and_output() {
        let target = InitialWindowGeometry {
            output_id: Some(1),
            outer_x: 461,
            outer_y: 0,
            outer_width: 944,
            outer_height: 1080,
            client_width: 944,
            client_height: 1042,
        };
        let exact = json!({
            "id": 10,
            "output-id": 1,
            "tiled-edges": 0,
            "fullscreen": false,
            "geometry": { "x": 461.0, "y": 0.0, "width": 944.0, "height": 1080.0 }
        });
        assert!(view_matches_geometry(&exact, target, 2));

        let tiled = json!({
            "id": 10,
            "output-id": 1,
            "tiled-edges": 5,
            "fullscreen": false,
            "geometry": { "x": 461.0, "y": 0.0, "width": 944.0, "height": 1080.0 }
        });
        assert!(!view_matches_geometry(&tiled, target, 2));

        let wrong_x = json!({
            "id": 10,
            "output-id": 1,
            "tiled-edges": 0,
            "fullscreen": false,
            "geometry": { "x": 933.0, "y": 0.0, "width": 944.0, "height": 1080.0 }
        });
        assert!(!view_matches_geometry(&wrong_x, target, 2));

        let wrong_output = json!({
            "id": 10,
            "output-id": 2,
            "tiled-edges": 0,
            "fullscreen": false,
            "geometry": { "x": 461.0, "y": 0.0, "width": 944.0, "height": 1080.0 }
        });
        assert!(!view_matches_geometry(&wrong_output, target, 2));
    }

    #[test]
    fn apply_acrylic_skips_legacy_opacity_watcher_autostart_when_systemd_target_is_present() {
        let dir = std::env::temp_dir().join(format!(
            "kanso-settings-acrylic-systemd-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = KansoPaths::new(&dir, &dir);
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[autostart]\nautostart_wf_shell = false\nportal = sh -c 'systemctl --user start --no-block kanso-session.target'\n\n[blur]\nmethod = kawase\n",
        )
        .unwrap();

        let cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        let _ = apply_acrylic_config(&paths, &cfg, false).unwrap();
        let written = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(
            !written.contains("opacity_watcher"),
            "systemd-supervised wayfire.ini should not get duplicate opacity_watcher entry: {written}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_acrylic_syncs_scale_highlight_to_active_system_accent() {
        let dir = std::env::temp_dir().join(format!(
            "kanso-settings-acrylic-scale-accent-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = KansoPaths::new(&dir, &dir);
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[scale]\ntoggle = <super> KEY_TAB\nhighlight_color = 0.000 0.000 1.000 0.850\n",
        )
        .unwrap();

        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        cfg.apply_accent_preset(AccentPreset::Rose);
        let _ = apply_acrylic_config(&paths, &cfg, false).unwrap();
        let written = fs::read_to_string(paths.wayfire_ini()).unwrap();
        let expected = cfg.active_accent().with_alpha(0.85).to_wayfire_str();
        assert_eq!(
            get_key(&written, "scale", "highlight_color").as_deref(),
            Some(expected.as_str()),
            "expected [scale] highlight_color to match Rose system accent: {written}"
        );
        assert_eq!(
            get_key(&written, "scale", "close_hover_color").as_deref(),
            Some("0.882 0.114 0.282 0.940")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn outline_and_bevel_tweaks_roundtrip_across_wayfire_tokens_and_themes() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\nmethod = kawase\n").unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_default_tokens_css(ThemeMode::Dark),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_default_tokens_css(ThemeMode::Light),
        )
        .unwrap();

        // 1. Customize Dark outline & bevel color + opacity (outline & bevel start enabled by default)
        let mut cfg = load_acrylic_config(&paths);
        assert!(cfg.outline_enabled);
        assert!(cfg.bevel_enabled);
        cfg.outline_enabled = true;
        cfg.set_active_outline_color(RgbaColor::from_hex_str("#3366ff").unwrap());
        cfg.set_active_outline_opacity(0.40);
        cfg.set_active_bevel_color(RgbaColor::from_hex_str("#ffcc88").unwrap());
        cfg.set_active_bevel_opacity(0.60);
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf, "pixdecor", "outline_width").as_deref(),
            Some("1.0")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "outline_color").as_deref(),
            Some("0.200 0.400 1.000 0.400")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "inactive_outline_color").as_deref(),
            Some("0.200 0.400 1.000 0.225")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "top_bevel_width").as_deref(),
            Some("2.0")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "top_bevel_color").as_deref(),
            Some("1.000 0.800 0.533 0.600")
        );
        assert_eq!(
            get_key(&wf, "pixdecor", "inactive_top_bevel_color").as_deref(),
            Some("1.000 0.800 0.533 0.267")
        );

        let dark_css = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_css.contains("@define-color kanso_outline      rgba(51, 102, 255, 0.40);"));
        assert!(
            dark_css.contains("@define-color kanso_top_bevel          rgba(255, 204, 136, 0.60);")
        );
        assert!(
            dark_css.contains("@define-color kanso_top_bevel_inactive rgba(255, 204, 136, 0.27);")
        );

        // Light mode retained its own defaults while Dark was edited
        let light_css = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(light_css.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.20);"));
        assert!(
            light_css.contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.78);")
        );

        // 2. Toggle outline & bevel OFF -> widths become 0.0 and CSS alphas 0.00 while saved color/opacity persist
        let mut off_cfg = load_acrylic_config(&paths);
        assert_eq!(off_cfg.active_outline().to_hex(), "#3366ff");
        assert!((off_cfg.active_outline().a - 0.40).abs() < 1e-3);
        assert_eq!(off_cfg.active_bevel().to_hex(), "#ffcc88");
        assert!((off_cfg.active_bevel().a - 0.60).abs() < 1e-3);

        off_cfg.outline_enabled = false;
        off_cfg.bevel_enabled = false;
        off_cfg.corner_radius = 0;
        off_cfg.shadow_radius = 0;
        apply_acrylic_config(&paths, &off_cfg, false).unwrap();

        let wf_off = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_off, "pixdecor", "outline_width").as_deref(),
            Some("0.0")
        );
        assert_eq!(
            get_key(&wf_off, "pixdecor", "top_bevel_width").as_deref(),
            Some("0.0")
        );
        assert_eq!(
            get_key(&wf_off, "pixdecor", "overlay_engine").as_deref(),
            Some("none")
        );

        let dark_css_off = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_css_off.contains("@define-color kanso_outline      rgba(51, 102, 255, 0.00);"));
        assert!(dark_css_off
            .contains("@define-color kanso_top_bevel          rgba(255, 204, 136, 0.00);"));
        assert!(dark_css_off
            .contains("@define-color kanso_top_bevel_inactive rgba(255, 204, 136, 0.00);"));

        // Reloading while off preserves saved color and opacity so turning back on restores them
        let reloaded_off = load_acrylic_config(&paths);
        assert!(!reloaded_off.outline_enabled);
        assert!(!reloaded_off.bevel_enabled);
        assert_eq!(reloaded_off.active_outline().to_hex(), "#3366ff");
        assert!((reloaded_off.active_outline().a - 0.40).abs() < 1e-3);
        assert_eq!(reloaded_off.active_bevel().to_hex(), "#ffcc88");
        assert!((reloaded_off.active_bevel().a - 0.60).abs() < 1e-3);

        // 3. Enabling ONLY bevel keeps overlay_engine = rounded_corners even with 0 corners/shadow/outline
        let mut bevel_only = reloaded_off;
        bevel_only.bevel_enabled = true;
        bevel_only.set_bevel_same_for_both(true);
        apply_acrylic_config(&paths, &bevel_only, false).unwrap();

        let wf_bevel = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_bevel, "pixdecor", "overlay_engine").as_deref(),
            Some("rounded_corners")
        );
        assert_eq!(
            get_key(&wf_bevel, "pixdecor", "top_bevel_width").as_deref(),
            Some("2.0")
        );
        let synced_light = load_acrylic_config(&paths);
        assert!(synced_light.bevel_same_for_both);
        assert_eq!(synced_light.bevel_light.to_hex(), "#ffcc88");
        // Opacity remains per-mode so Light keeps its own default opacity unless explicitly changed
        assert!((synced_light.bevel_light.a - 0.78).abs() < 1e-3);
    }

    #[test]
    fn nearest_gnome_accent_maps_all_presets_cleanly() {
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Cobalt.dark_color()),
            "blue"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Ice.dark_color()),
            "teal"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Sage.dark_color()),
            "green"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Iris.dark_color()),
            "pink"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Iris.light_color()),
            "purple"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Rose.dark_color()),
            "red"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Amber.dark_color()),
            "yellow"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Copper.dark_color()),
            "orange"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Graphite.dark_color()),
            "slate"
        );
        assert_eq!(
            nearest_gnome_accent_color(AccentPreset::Graphite.light_color()),
            "slate"
        );
    }

    #[test]
    fn accent_change_flips_live_gtk_theme_slot_and_installs_wrappers() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-4.0")).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\n[pixdecor]\n[scale]\n").unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_default_tokens_css(ThemeMode::Dark),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_default_tokens_css(ThemeMode::Light),
        )
        .unwrap();
        let initial_ini =
            "[Settings]\ngtk-theme-name=Kanso-a-dark\ngtk-application-prefer-dark-theme=1\n";
        fs::write(paths.gtk3_settings_ini(), initial_ini).unwrap();
        fs::write(paths.gtk4_settings_ini(), initial_ini).unwrap();

        // Changing accent in Dark mode must flip Kanso-a-dark -> Kanso-b-dark and clear prefer-dark=1
        let mut cfg = load_acrylic_config(&paths);
        cfg.apply_accent_preset(AccentPreset::Cobalt);
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let gtk3 = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        let gtk4 = fs::read_to_string(paths.gtk4_settings_ini()).unwrap();
        assert_eq!(
            get_key(&gtk3, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-b-dark")
        );
        assert_eq!(
            get_key(&gtk3, "Settings", "gtk-application-prefer-dark-theme").as_deref(),
            Some("0")
        );
        assert_eq!(
            get_key(&gtk4, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-b-dark")
        );
        assert!(paths
            .user_themes_dir()
            .join("Kanso-b-dark/gtk-3.0/gtk.css")
            .is_file());
        assert!(paths
            .user_themes_dir()
            .join("Kanso-b-dark/gtk-4.0/gtk-dark.css")
            .is_file());

        // Second accent change flips Kanso-b-dark -> Kanso-a-dark
        cfg.apply_accent_preset(AccentPreset::Rose);
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let gtk3_second = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert_eq!(
            get_key(&gtk3_second, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-a-dark")
        );

        // Changing a Wayfire-only blur parameter without altering tokens must not churn gtk-theme-name
        cfg.active_material_mut().kawase_offset = 3.5;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let gtk3_blur_only = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert_eq!(
            get_key(&gtk3_blur_only, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-a-dark")
        );
    }

    #[test]
    fn formats_atomic_dconf_interface_patch() {
        let patch = format_dconf_interface_patch("blue", "Kanso-b-dark");
        assert_eq!(
            patch,
            "[/]\naccent-color='blue'\ngtk-theme='Kanso-b-dark'\n"
        );
    }

    #[test]
    fn dark_light_dark_roundtrip_preserves_per_mode_tint_bevel_off_and_outline_off() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-4.0")).unwrap();
        fs::create_dir_all(paths.config_dir().join("foot")).unwrap();
        fs::create_dir_all(paths.config_dir().join("Kvantum")).unwrap();
        fs::create_dir_all(paths.config_dir().join("hypr")).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[core]\n[expo]\n[blur]\n[pixdecor]\n[scale]\n",
        )
        .unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_default_tokens_css(ThemeMode::Dark),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_default_tokens_css(ThemeMode::Light),
        )
        .unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-theme-name=Kanso-a-dark\ngtk-icon-theme-name=Kanso-Dark\ngtk-application-prefer-dark-theme=0\n",
        )
        .unwrap();
        fs::write(
            paths.gtk4_settings_ini(),
            "[Settings]\ngtk-theme-name=Kanso-a-dark\ngtk-icon-theme-name=Kanso-Dark\ngtk-application-prefer-dark-theme=0\n",
        )
        .unwrap();
        fs::write(paths.kvantum_conf(), "[General]\ntheme=KansoAcrylicDark\n").unwrap();

        // Customize Dark mode: custom tint, bevel OFF, outline OFF, custom blur & opacity
        let mut cfg = load_acrylic_config(&paths);
        cfg.set_active_tint_color(RgbaColor::from_hex_str("#1a2b3c").unwrap());
        cfg.set_active_tint_alpha(0.35);
        cfg.bevel_enabled = false;
        cfg.outline_enabled = false;
        cfg.active_material_mut().noise_strength = 0.033;
        cfg.active_material_mut().surface_opacity = 0.70;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        // Switch Dark -> Light (Light retains its own independent v2 defaults!)
        switch_theme_mode(&paths, ThemeMode::Light, false).unwrap();
        let light_cfg = load_acrylic_config(&paths);
        assert_eq!(light_cfg.mode, ThemeMode::Light);
        assert!(!light_cfg.bevel_enabled);
        assert!(!light_cfg.outline_enabled);
        assert_eq!(light_cfg.active_tint().to_hex(), "#ffffff");
        assert!((light_cfg.active_tint().a - 0.06).abs() < 0.01);
        assert!((light_cfg.active_material().surface_opacity - 0.82).abs() < 1e-4);
        assert!((light_cfg.active_material().noise_strength - 0.015).abs() < 1e-4);
        let light_wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&light_wf, "pixdecor", "top_bevel_width").as_deref(),
            Some("0.0")
        );
        assert_eq!(
            get_key(&light_wf, "pixdecor", "outline_width").as_deref(),
            Some("0.0")
        );
        // Scale bg_color alpha scales gently with Light's own surface_opacity (0.82 -> 0.89 + 0.08*0.82 = 0.956)
        assert_eq!(
            get_key(&light_wf, "scale", "bg_color").as_deref(),
            Some("0.965 0.965 0.965 0.956")
        );
        // Scale border_color remains a visible structural hairline even with Window Outline OFF
        assert_eq!(
            get_key(&light_wf, "scale", "border_color").as_deref(),
            Some("0.000 0.000 0.000 0.200")
        );
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.00);"));
        assert!(light_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.00);"));

        // Customize Light tint + opacity too, then switch Light -> Dark
        let mut light_edit = load_acrylic_config(&paths);
        light_edit.set_active_tint_color(RgbaColor::from_hex_str("#ddeeff").unwrap());
        light_edit.set_active_tint_alpha(0.22);
        light_edit.active_material_mut().surface_opacity = 0.90;
        apply_acrylic_config(&paths, &light_edit, false).unwrap();

        switch_theme_mode(&paths, ThemeMode::Dark, false).unwrap();
        let dark_again = load_acrylic_config(&paths);
        assert_eq!(dark_again.mode, ThemeMode::Dark);
        assert!(!dark_again.bevel_enabled);
        assert!(!dark_again.outline_enabled);
        assert_eq!(dark_again.active_tint().to_hex(), "#1a2b3c");
        assert!((dark_again.active_tint().a - 0.35).abs() < 0.01);
        assert_eq!(dark_again.tint_light.to_hex(), "#ddeeff");
        assert!((dark_again.tint_light.a - 0.22).abs() < 0.01);
        assert!((dark_again.material_dark.surface_opacity - 0.70).abs() < 1e-4);
        assert!((dark_again.material_light.surface_opacity - 0.90).abs() < 1e-4);
        let dark_wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&dark_wf, "blur", "tint_alpha").as_deref(),
            Some("0.35")
        );
        assert_eq!(
            get_key(&dark_wf, "blur", "noise_strength").as_deref(),
            Some("0.033")
        );
    }

    #[test]
    fn kvantum_theme_sync_updates_opacity_and_accent_colors() {
        let base = concat!(
            "[%General]\n",
            "reduce_window_opacity=50\n",
            "reduce_menu_opacity=50\n\n",
            "[GeneralColors]\n",
            "highlight.color=#e79ad4\n",
            "highlight.text.color=#161616\n",
            "link.color=#e79ad4\n",
            "progress.indicator.text.color=#161616\n",
        );
        let cobalt = RgbaColor::from_hex_str("#1d4ed8").unwrap();
        let updated = sync_kvantum_theme_kvconfig(base, 30, cobalt);
        assert!(updated.contains("reduce_window_opacity=30"));
        assert!(updated.contains("reduce_menu_opacity=30"));
        assert!(updated.contains("highlight.color=#1d4ed8"));
        assert!(updated.contains("link.color=#1d4ed8"));
        // Dark cobalt needs light contrast text
        assert!(updated.contains("highlight.text.color=#ffffff"));
        assert!(updated.contains("progress.indicator.text.color=#ffffff"));
    }

    #[test]
    fn hyprlock_sync_updates_blur_and_accent_while_preserving_custom_wallpaper() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        let hypr = concat!(
            "background {\n",
            "    path = /home/custom/my-wall.png\n",
            "    blur_passes = 3\n",
            "    noise = 0.020\n",
            "    contrast = 1.00\n",
            "    vibrancy = 0.25\n",
            "}\n",
            "input-field {\n",
            "    inner_color = rgba(22, 22, 22, 0.72)\n",
            "    outer_color = rgba(255, 255, 255, 0.16)\n",
            "    font_color = rgba(242, 242, 242, 0.96)\n",
            "    check_color = rgba(231, 154, 212, 0.92)\n",
            "}\n",
            "label {\n",
            "    color = rgba(242, 242, 242, 0.95)\n",
            "}\n",
        );
        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Light);
        cfg.active_material_mut().kawase_iterations = 4;
        cfg.active_material_mut().noise_strength = 0.031;
        cfg.active_material_mut().contrast = 1.12;
        cfg.active_material_mut().vibrancy = 0.45;
        cfg.apply_accent_preset(AccentPreset::Cobalt);

        let (updated, swapped) = sync_hyprlock_conf(hypr, &cfg, &paths, true);
        assert!(!swapped, "custom wallpaper must never be overwritten");
        assert!(updated.contains("path = /home/custom/my-wall.png"));
        assert!(updated.contains("blur_passes = 4"));
        assert!(updated.contains("noise = 0.031"));
        assert!(updated.contains("contrast = 1.12"));
        assert!(updated.contains("vibrancy = 0.45"));
        assert!(updated.contains("inner_color = rgba(250, 250, 250, 0.88)"));
        assert!(updated.contains("outer_color = rgba(0, 0, 0, 0.20)"));
        assert!(updated.contains("check_color = rgba(37, 99, 235, 0.90)"));
    }

    #[test]
    fn derive_shell_radius_scales_proportionally_and_clamps() {
        assert_eq!(derive_shell_radius(20), 10);
        assert_eq!(derive_shell_radius(19), 10);
        assert_eq!(derive_shell_radius(18), 9);
        assert_eq!(derive_shell_radius(16), 8);
        assert_eq!(derive_shell_radius(12), 6);
        assert_eq!(derive_shell_radius(10), 5);
        assert_eq!(derive_shell_radius(8), 4);
        assert_eq!(derive_shell_radius(2), 1);
        assert_eq!(derive_shell_radius(1), 1);
        assert_eq!(derive_shell_radius(0), 0);
        assert_eq!(derive_shell_radius(-4), 0);
        assert_eq!(derive_shell_radius(42), 10);
    }

    #[test]
    fn geometry_css_and_appearance_ini_persist_and_trigger_live_gtk_reload_only_on_change() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-4.0")).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\n[pixdecor]\n[scale]\n").unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_default_tokens_css(ThemeMode::Dark),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_default_tokens_css(ThemeMode::Light),
        )
        .unwrap();
        fs::write(paths.geometry_css(), render_geometry_css(20)).unwrap();
        let initial_ini =
            "[Settings]\ngtk-theme-name=Kanso-a-dark\ngtk-application-prefer-dark-theme=0\n";
        fs::write(paths.gtk3_settings_ini(), initial_ini).unwrap();
        fs::write(paths.gtk4_settings_ini(), initial_ini).unwrap();

        // Changing only corner_radius (20 -> 0) must persist [geometry], update geometry.css,
        // and flip Kanso-a-dark -> Kanso-b-dark for live GTK3/GTK4 reload.
        let mut cfg = load_acrylic_config(&paths);
        cfg.corner_radius = 0;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let app_ini = fs::read_to_string(paths.appearance_ini()).unwrap();
        assert_eq!(
            get_key(&app_ini, "geometry", "corner_radius").as_deref(),
            Some("0")
        );
        assert_eq!(
            get_key(&app_ini, "geometry", "shell_radius").as_deref(),
            Some("0")
        );
        let geo_default = render_geometry_css(20);
        assert!(geo_default.contains(
            ".csd menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),"
        ));
        assert!(geo_default.contains(
            "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,"
        ));
        assert!(geo_default.contains("border-radius: 0px 8px 0px 0px;"));
        for (window, inner) in [(0, 0), (6, 0), (16, 4), (20, 6)] {
            let css = render_geometry_css(window);
            let (_, rows) = css.split_once("popover.menu modelbutton,").unwrap();
            assert!(rows.contains("menuitem,"));
            assert_eq!(
                rows.split_once('{')
                    .unwrap()
                    .1
                    .split_once('}')
                    .unwrap()
                    .0
                    .trim(),
                format!("border-radius: {inner}px;")
            );
        }
        let geo_css = fs::read_to_string(paths.geometry_css()).unwrap();
        assert!(geo_css.contains("border-radius: 0px;"));
        assert!(geo_css.contains("border-radius: 0px 0px 0px 0px;"));
        assert!(geo_css.contains(
            "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,\n\
.menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,\n\
.context-menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem {\n\
    border-radius: 0px;\n\
}"
        ));
        let gtk3_after = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert_eq!(
            get_key(&gtk3_after, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-b-dark")
        );
        let wrapper_css =
            fs::read_to_string(paths.user_themes_dir().join("Kanso-b-dark/gtk-3.0/gtk.css"))
                .unwrap();
        assert!(wrapper_css.contains("geometry.css"));

        // Re-applying with no changes must NOT flip gtk-theme-name again.
        let reloaded = load_acrylic_config(&paths);
        assert_eq!(reloaded.corner_radius, 0);
        apply_acrylic_config(&paths, &reloaded, false).unwrap();
        let gtk3_noop = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert_eq!(
            get_key(&gtk3_noop, "Settings", "gtk-theme-name").as_deref(),
            Some("Kanso-b-dark")
        );
    }

    #[test]
    fn opaque_apps_sync_blur_opaque_views_and_backing_color_and_allow_clearing() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[blur]\nmethod = kawase\n\n[window-rules]\nrule_media_opaque = on created if (app_id contains \"mpv\" | app_id contains \"firefox\") then set alpha 1.00\n",
        )
        .unwrap();

        // Legacy wayfire.ini without blur/opaque_views still loads from rule_media_opaque
        let legacy = load_acrylic_config(&paths);
        assert_eq!(legacy.opaque_apps, vec!["mpv", "firefox"]);

        // Applying writes blur/opaque_views + Dark opaque_background_color
        let mut cfg = legacy;
        cfg.opaque_apps = vec!["mpv".into(), "imv".into(), "firefox".into()];
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let wf_dark = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_dark, "blur", "opaque_views").as_deref(),
            Some("app_id contains \"mpv\" | app_id contains \"imv\" | app_id contains \"firefox\"")
        );
        assert_eq!(
            get_key(&wf_dark, "blur", "opaque_background_color").as_deref(),
            Some("0.086 0.086 0.086 1.000")
        );

        // Switching to Light mode updates opaque_background_color to Light neutral surface
        cfg.mode = ThemeMode::Light;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let wf_light = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_light, "blur", "opaque_background_color").as_deref(),
            Some("0.965 0.965 0.965 1.000")
        );

        // Clearing opaque_apps sets blur/opaque_views = none, removes rule_media_opaque, and reloads empty
        cfg.opaque_apps.clear();
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let wf_cleared = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_cleared, "blur", "opaque_views").as_deref(),
            Some("none")
        );
        assert_eq!(
            get_key(&wf_cleared, "window-rules", "rule_media_opaque"),
            None
        );
        let reloaded_empty = load_acrylic_config(&paths);
        assert!(reloaded_empty.opaque_apps.is_empty());
    }

    #[test]
    fn shell_outline_independent_and_follow_window_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.tokens_dark_css(), "").unwrap();
        fs::write(paths.tokens_light_css(), "").unwrap();

        // 1. Default values have Window Outline ON and Shell Outline following Window Outline.
        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert!(cfg.shell_outline_enabled);
        assert!(cfg.shell_outline_follow_window);
        assert!(cfg.outline_enabled);
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let dark_css = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        let light_css = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(dark_css.contains("@define-color kanso_shell_outline rgba(0, 0, 0, 0.16);"));
        assert!(light_css.contains("@define-color kanso_shell_outline rgba(0, 0, 0, 0.20);"));
        assert!(dark_css.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.16);"));

        // 2. Switching Follow OFF exposes independent Shell Outline; custom values persist across reload and disabling sets alpha to 0.00.
        cfg.shell_outline_follow_window = false;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let dark_indep_default = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_indep_default
            .contains("@define-color kanso_shell_outline rgba(255, 255, 255, 0.11);"));

        cfg.set_active_shell_outline_color(RgbaColor::from_rgb_u8(0x22, 0x88, 0xEE));
        cfg.set_active_shell_outline_opacity(0.45);
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let reloaded = load_acrylic_config(&paths);
        assert!(reloaded.shell_outline_enabled);
        assert!(!reloaded.shell_outline_follow_window);
        assert_eq!(reloaded.shell_outline_dark.to_rgb_u8(), (0x22, 0x88, 0xEE));
        assert!((reloaded.shell_outline_dark.a - 0.45).abs() < 0.005);
        let dark_custom = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_custom.contains("@define-color kanso_shell_outline rgba(34, 136, 238, 0.45);"));

        cfg.shell_outline_enabled = false;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let dark_off = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(dark_off.contains("@define-color kanso_shell_outline rgba(34, 136, 238, 0.00);"));

        // 3. Follow Window Outline mirrors Window Outline's enabled state, color, and opacity.
        cfg.shell_outline_enabled = true;
        cfg.shell_outline_follow_window = true;
        cfg.outline_enabled = true;
        cfg.set_active_outline_color(RgbaColor::from_rgb_u8(0xAA, 0x55, 0xCC));
        cfg.set_active_outline_opacity(0.60);
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let dark_follow_on = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(
            dark_follow_on.contains("@define-color kanso_shell_outline rgba(170, 85, 204, 0.60);")
        );

        // Turning Window Outline OFF while following turns Shell Outline transparent too.
        cfg.outline_enabled = false;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let dark_follow_off = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(
            dark_follow_off.contains("@define-color kanso_shell_outline rgba(170, 85, 204, 0.00);")
        );

        // Turning Follow OFF restores the saved independent Shell Outline without losing it.
        let mut restored = load_acrylic_config(&paths);
        assert!(restored.shell_outline_follow_window);
        assert!(restored.shell_outline_enabled);
        assert_eq!(restored.shell_outline_dark.to_rgb_u8(), (0x22, 0x88, 0xEE));
        restored.shell_outline_follow_window = false;
        apply_acrylic_config(&paths, &restored, false).unwrap();
        let dark_restored = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(
            dark_restored.contains("@define-color kanso_shell_outline rgba(34, 136, 238, 0.45);")
        );
    }

    #[test]
    fn serde_wire_compatibility_migrates_v1_payloads_and_rejects_non_finite() {
        // 1. Legacy v1 payload with shared scalars & active tint mirrors
        let v1_json = r#"{
            "mode": "light",
            "surface_opacity": 0.72,
            "inner_surface_opacity": 0.44,
            "kawase_offset": 1.6,
            "kawase_iterations": 2,
            "kawase_degrade": 2,
            "noise_strength": 0.011,
            "vibrancy": 0.18,
            "contrast": 1.04,
            "tint_color": {"r": 0.2, "g": 0.4, "b": 0.6, "a": 1.0},
            "tint_alpha": 0.15
        }"#;
        let parsed: AcrylicConfig = serde_json::from_str(v1_json).unwrap();
        assert_eq!(parsed.mode, ThemeMode::Light);
        assert!((parsed.material_dark.surface_opacity - 0.72).abs() < 1e-6);
        assert!((parsed.material_light.surface_opacity - 0.72).abs() < 1e-6);
        assert!((parsed.material_light.inner_surface_opacity - 0.44).abs() < 1e-6);
        assert_eq!(parsed.material_light.kawase_iterations, 2);
        // Legacy tint_color/tint_alpha populate only the serialized active mode (Light)
        assert!((parsed.tint_light.r - 0.2).abs() < 1e-6);
        assert!((parsed.tint_light.a - 0.15).abs() < 1e-6);
        assert_eq!(parsed.tint_dark, DEFAULT_TINT_DARK);

        // 2. Mixed v1/v2 payload: explicit per-mode fields win over legacy scalars
        let mixed_json = r#"{
            "mode": "dark",
            "surface_opacity": 0.60,
            "material_light": {"surface_opacity": 0.91, "noise_strength": 0.008},
            "surface_opacity_dark": 0.48
        }"#;
        let mixed: AcrylicConfig = serde_json::from_str(mixed_json).unwrap();
        assert!((mixed.material_dark.surface_opacity - 0.48).abs() < 1e-6);
        assert!((mixed.material_light.surface_opacity - 0.91).abs() < 1e-6);
        assert!((mixed.material_light.noise_strength - 0.008).abs() < 1e-6);

        // 3. Canonical v2 serialization omits legacy shared keys and round-trips distinct modes
        let mut v2 = AcrylicConfig::kanso_default(ThemeMode::Dark);
        v2.material_dark.surface_opacity = 0.45;
        v2.material_light.surface_opacity = 0.88;
        v2.material_dark.kawase_iterations = 0;
        v2.material_light.kawase_iterations = 3;
        let serialized = serde_json::to_string(&v2).unwrap();
        assert!(!serialized.contains("\"tint_color\""));
        assert!(!serialized.contains("\"tint_alpha\""));
        let roundtrip: AcrylicConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip.mode, v2.mode);
        assert_eq!(roundtrip.material_dark, v2.material_dark);
        assert_eq!(roundtrip.material_light, v2.material_light);
        assert_eq!(
            roundtrip.accent_dark.to_rgb_u8(),
            v2.accent_dark.to_rgb_u8()
        );
        assert_eq!(
            roundtrip.accent_light.to_rgb_u8(),
            v2.accent_light.to_rgb_u8()
        );
        assert_eq!(roundtrip.tint_dark, v2.tint_dark);
        assert_eq!(roundtrip.tint_light, v2.tint_light);
        assert_eq!(roundtrip.outline_dark, v2.outline_dark);
        assert_eq!(roundtrip.outline_light, v2.outline_light);
        assert_eq!(roundtrip.bevel_dark, v2.bevel_dark);
        assert_eq!(roundtrip.bevel_light, v2.bevel_light);
    }

    #[test]
    fn legacy_v1_home_upgrades_stock_light_while_preserving_custom_values() {
        // Case A: Stock legacy v1 home (Light 0.50/0.35, bevel 0.15, shell_outline 0.11, tint #f4f6fa@0.00)
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[blur]\nmethod = kawase\nkawase_offset = 2.00\nkawase_iterations = 3\nkawase_degrade = 3\nnoise_strength = 0.020\nvibrancy = 0.25\ncontrast = 1.00\ntint_color = 0.000 0.000 0.000 1.000\ntint_alpha = 0.00\n",
        )
        .unwrap();
        fs::write(
            paths.tokens_dark_css(),
            "@define-color kanso_bg rgba(22, 22, 22, 0.50);\n@define-color kanso_bg_elevated rgba(32, 32, 32, 0.35);\n@define-color kanso_accent #e79ad4;\n",
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            "@define-color kanso_bg rgba(246, 246, 246, 0.50);\n@define-color kanso_bg_elevated rgba(236, 236, 236, 0.35);\n@define-color kanso_accent #6d28d9;\n",
        )
        .unwrap();
        fs::write(
            paths.appearance_ini(),
            "[tint]\ndark_color = #000000\ndark_alpha = 0.00\nlight_color = #f4f6fa\nlight_alpha = 0.00\n\n\
             [outline]\nenabled = false\ndark_color = #000000\ndark_opacity = 0.16\nlight_color = #000000\nlight_opacity = 0.18\n\n\
             [shell_outline]\nenabled = true\ndark_color = #ffffff\ndark_opacity = 0.11\nlight_color = #000000\nlight_opacity = 0.11\n\n\
             [bevel]\nenabled = true\ndark_color = #ffffff\ndark_opacity = 0.15\nlight_color = #ffffff\nlight_opacity = 0.15\n",
        )
        .unwrap();

        let migrated = load_acrylic_config(&paths);
        assert!((migrated.material_dark.surface_opacity - 0.50).abs() < 1e-4);
        assert!((migrated.material_dark.inner_surface_opacity - 0.35).abs() < 1e-4);
        assert!((migrated.material_light.surface_opacity - 0.82).abs() < 1e-4);
        assert!((migrated.material_light.inner_surface_opacity - 0.55).abs() < 1e-4);
        assert!((migrated.material_light.noise_strength - 0.015).abs() < 1e-4);
        assert!((migrated.material_light.vibrancy - 0.12).abs() < 1e-4);
        assert!((migrated.material_light.contrast - 0.96).abs() < 1e-4);
        assert_eq!(migrated.tint_light.to_hex(), "#ffffff");
        assert!((migrated.tint_light.a - 0.06).abs() < 1e-4);
        assert!((migrated.bevel_light.a - 0.78).abs() < 1e-4);
        assert!((migrated.shell_outline_light.a - 0.20).abs() < 1e-4);
        assert!((migrated.outline_light.a - 0.20).abs() < 1e-4);

        // Fresh skel Dark home (no appearance.ini, wayfire.ini with Dark default 3.00/2/4) keeps Light at 2.00/2/4
        let tmp_skel = TempDir::new().unwrap();
        let spaths = KansoPaths::new(tmp_skel.path(), tmp_skel.path().join("sys"));
        fs::create_dir_all(spaths.kanso_dir()).unwrap();
        fs::write(spaths.theme_state(), "dark\n").unwrap();
        fs::write(
            spaths.wayfire_ini(),
            "[blur]\nmethod = kawase\nkawase_offset = 3.00\nkawase_iterations = 2\nkawase_degrade = 4\nnoise_strength = 0.020\nvibrancy = 0.25\ncontrast = 1.00\ntint_color = 0.000 0.000 0.000 1.000\ntint_alpha = 0.00\n\n[pixdecor]\noutline_width = 1.0\ntop_bevel_width = 2.0\n",
        )
        .unwrap();
        let skel_loaded = load_acrylic_config(&spaths);
        assert_eq!(skel_loaded.material_dark, DEFAULT_MATERIAL_DARK);
        assert_eq!(skel_loaded.material_light, DEFAULT_MATERIAL_LIGHT);
        assert_eq!(skel_loaded.detect_preset(), Some(AcrylicPreset::Standard));

        // Case B: Customized legacy v1 home preserves custom Light opacities, Performance blur, and custom bevel
        let tmp_custom = TempDir::new().unwrap();
        let cpaths = KansoPaths::new(tmp_custom.path(), tmp_custom.path().join("sys"));
        fs::create_dir_all(cpaths.kanso_dir()).unwrap();
        fs::write(cpaths.theme_state(), "dark\n").unwrap();
        fs::write(
            cpaths.wayfire_ini(),
            "[blur]\nmethod = kawase\nkawase_offset = 0.00\nkawase_iterations = 0\nkawase_degrade = 3\nnoise_strength = 0.000\nvibrancy = 0.00\ncontrast = 1.00\n",
        )
        .unwrap();
        fs::write(
            cpaths.tokens_dark_css(),
            "@define-color kanso_bg rgba(22, 22, 22, 1.00);\n@define-color kanso_bg_elevated rgba(32, 32, 32, 1.00);\n",
        )
        .unwrap();
        fs::write(
            cpaths.tokens_light_css(),
            "@define-color kanso_bg rgba(246, 246, 246, 0.73);\n@define-color kanso_bg_elevated rgba(236, 236, 236, 0.62);\n",
        )
        .unwrap();
        fs::write(
            cpaths.appearance_ini(),
            "[bevel]\nenabled = true\nlight_color = #ddeeff\nlight_opacity = 0.65\n",
        )
        .unwrap();

        let custom = load_acrylic_config(&cpaths);
        assert!((custom.material_dark.surface_opacity - 1.00).abs() < 1e-4);
        assert!((custom.material_light.surface_opacity - 0.73).abs() < 1e-4);
        assert!((custom.material_light.inner_surface_opacity - 0.62).abs() < 1e-4);
        assert_eq!(custom.material_dark.kawase_iterations, 0);
        assert_eq!(custom.material_light.kawase_iterations, 0);
        assert_eq!(custom.bevel_light.to_hex(), "#ddeeff");
        assert!((custom.bevel_light.a - 0.65).abs() < 1e-4);
    }

    #[test]
    fn active_mode_edits_leave_inactive_mode_files_unchanged_and_reset_preserves_other_mode() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.foot_theme_dark().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\n[pixdecor]\n[scale]\n").unwrap();
        fs::write(
            paths.tokens_dark_css(),
            render_default_tokens_css(ThemeMode::Dark),
        )
        .unwrap();
        fs::write(
            paths.tokens_light_css(),
            render_default_tokens_css(ThemeMode::Light),
        )
        .unwrap();
        fs::write(paths.foot_theme_dark(), "[colors-dark]\nalpha=0.50\n").unwrap();
        fs::write(paths.foot_theme_light(), "[colors-light]\nalpha=0.82\n").unwrap();

        // Seed v2 state with distinct Light customization
        let mut cfg = load_acrylic_config(&paths);
        cfg.material_light.surface_opacity = 0.91;
        cfg.material_light.inner_surface_opacity = 0.68;
        cfg.material_light.noise_strength = 0.009;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let light_tokens_before = fs::read_to_string(paths.tokens_light_css()).unwrap();
        let light_foot_before = fs::read_to_string(paths.foot_theme_light()).unwrap();

        // Edit Dark material sliders and apply
        cfg.active_material_mut().surface_opacity = 0.64;
        cfg.active_material_mut().inner_surface_opacity = 0.42;
        cfg.active_material_mut().noise_strength = 0.031;
        let actions = apply_acrylic_config(&paths, &cfg, false).unwrap();

        assert_eq!(
            fs::read_to_string(paths.tokens_light_css()).unwrap(),
            light_tokens_before
        );
        assert_eq!(
            fs::read_to_string(paths.foot_theme_light()).unwrap(),
            light_foot_before
        );
        assert!(
            !actions.iter().any(|a| a.contains("tokens-light.css")),
            "Dark edit should not rewrite unchanged tokens-light.css: {actions:?}"
        );
        assert!(
            !actions.iter().any(|a| a.contains("theme-light.ini")),
            "Dark edit should not rewrite unchanged theme-light.ini: {actions:?}"
        );

        // Resetting active mode (Dark) restores Dark defaults while preserving Light's 0.91/0.68/0.009!
        cfg.reset_active_mode_to_default();
        assert_eq!(cfg.material_dark, DEFAULT_MATERIAL_DARK);
        assert!((cfg.material_light.surface_opacity - 0.91).abs() < 1e-4);
        assert!((cfg.material_light.inner_surface_opacity - 0.68).abs() < 1e-4);
        assert!((cfg.material_light.noise_strength - 0.009).abs() < 1e-4);
    }

    #[test]
    fn derived_token_alphas_and_light_wcag_contrast_meet_phase_a_contract() {
        // Exact endpoint & Light curve verification
        assert_eq!(derived_token_alphas(ThemeMode::Dark, 0.50), (0.50, 0.50));
        assert_eq!(derived_token_alphas(ThemeMode::Light, 0.00), (0.00, 0.00));
        assert_eq!(derived_token_alphas(ThemeMode::Light, 0.82), (0.88, 0.92));
        assert_eq!(derived_token_alphas(ThemeMode::Light, 1.00), (1.00, 1.00));

        // Worst-case Light contrast over pure #000000 backdrop at default 0.82 window fill:
        // composited #f6f6f6 @ 0.82 over #000 = round(246 * 0.82) = 202 (#cacaca)
        let worst_light_bg = RgbaColor::from_rgb_u8(202, 202, 202);
        let light_fg = RgbaColor::from_hex_str("#181818").unwrap();
        let light_muted = RgbaColor::from_hex_str("#484848").unwrap();
        assert!(light_fg.contrast_ratio(worst_light_bg) >= 10.0);
        assert!(light_muted.contrast_ratio(worst_light_bg) >= 5.5);

        // accent_text_hex_for_mode guarantees >= 4.5:1 even for pathological accents
        let pale_yellow = RgbaColor::from_hex_str("#fef08a").unwrap();
        let light_resolved =
            RgbaColor::from_hex_str(&accent_text_hex_for_mode(ThemeMode::Light, pale_yellow))
                .unwrap();
        assert!(light_resolved.contrast_ratio(worst_light_bg) >= 4.5);

        let dark_navy = RgbaColor::from_hex_str("#1e1b4b").unwrap();
        let dark_resolved =
            RgbaColor::from_hex_str(&accent_text_hex_for_mode(ThemeMode::Dark, dark_navy)).unwrap();
        assert!(dark_resolved.contrast_ratio(RgbaColor::from_rgb_u8(0x28, 0x28, 0x28)) >= 4.5);

        // Publish ordering: mode_switch writes theme-state and tokens.css AFTER tokens-light.css and wayfire.ini
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\n[pixdecor]\n[scale]\n").unwrap();
        let actions = switch_theme_mode(&paths, ThemeMode::Light, false).unwrap();
        let idx_light_tok = actions
            .iter()
            .position(|a| a.contains("tokens-light.css"))
            .unwrap();
        let idx_wf = actions
            .iter()
            .position(|a| a.contains("wayfire.ini"))
            .unwrap();
        let idx_tokens_ptr = actions
            .iter()
            .position(|a| a.ends_with("/tokens.css"))
            .unwrap();
        let idx_state = actions
            .iter()
            .position(|a| a.ends_with("/theme-state"))
            .unwrap();
        assert!(idx_wf < idx_tokens_ptr);
        assert!(idx_light_tok < idx_tokens_ptr);
        assert!(idx_tokens_ptr < idx_state);
    }

    #[test]
    fn theme_switch_and_accent_change_sync_separate_gradient_wallpapers() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.hyprlock_conf().parent().unwrap()).unwrap();
        fs::write(paths.theme_state(), "dark\n").unwrap();
        fs::write(paths.wayfire_ini(), "[blur]\n[pixdecor]\n[scale]\n").unwrap();
        fs::write(
            paths.hyprlock_conf(),
            "background {\n    path = /usr/share/backgrounds/kanso/kanso-dark.png\n}\n",
        )
        .unwrap();

        let dark_accent = RgbaColor::from_hex_str("#ed1f4d").unwrap();
        let (grad_dark, _) = crate::wallpaper::apply_gradient_wallpaper(
            &paths,
            ThemeMode::Dark,
            dark_accent,
            777,
            crate::wallpaper::WallpaperFit::Crop,
            true,
            false,
        )
        .unwrap();
        assert_eq!(read_current_wallpaper(&paths), grad_dark);

        // Switching to Light swaps hyprlock to wallpaper-gradient-light.png and preserves Dark's seed.
        switch_theme_mode(&paths, ThemeMode::Light, false).unwrap();
        let grad_light = paths.gradient_wallpaper(false);
        assert_eq!(read_current_wallpaper(&paths), grad_light);
        assert!(grad_light.is_file());
        let lib = crate::wallpaper::WallpaperLibrary::load(&paths);
        assert_eq!(lib.gradient.dark.seed, 777);
        assert_eq!(
            lib.gradient.light.seed,
            crate::wallpaper::DEFAULT_GRADIENT_SEED_LIGHT
        );

        // Changing Light accent regenerates Light's gradient PNG with the same seed and leaves Dark untouched.
        let mut light_cfg = load_acrylic_config(&paths);
        light_cfg.apply_accent_preset(AccentPreset::Cobalt);
        let actions = apply_acrylic_config(&paths, &light_cfg, false).unwrap();
        assert!(actions.iter().any(|a| a.contains("[GENERATED]")));
        let lib_after = crate::wallpaper::WallpaperLibrary::load(&paths);
        assert_eq!(lib_after.gradient.dark.seed, 777);
        assert_eq!(
            lib_after.gradient.dark.rendered_accent.as_deref(),
            Some("#ed1f4d")
        );
        assert_eq!(
            lib_after.gradient.light.seed,
            crate::wallpaper::DEFAULT_GRADIENT_SEED_LIGHT
        );
        assert_eq!(
            lib_after.gradient.light.rendered_accent.as_deref(),
            Some(
                AccentPreset::Cobalt
                    .light_hex()
                    .to_ascii_lowercase()
                    .as_str()
            )
        );

        // Switching back to Dark restores wallpaper-gradient-dark.png with Dark's exact seed.
        switch_theme_mode(&paths, ThemeMode::Dark, false).unwrap();
        assert_eq!(read_current_wallpaper(&paths), grad_dark);
    }

    #[test]
    fn skip_csd_rounded_corners_defaults_off_and_roundtrips() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path().join("sys"));

        // Default is off (pixdecor applies rounded corners to CSD apps).
        let mut cfg = load_acrylic_config(&paths);
        assert!(!cfg.skip_csd_rounded_corners);

        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        let app = fs::read_to_string(paths.appearance_ini()).unwrap();
        assert_eq!(
            get_key(&wf, "pixdecor", "csd_rounded_corners").as_deref(),
            Some("true")
        );
        assert_eq!(
            get_key(&app, "geometry", "skip_csd_rounded_corners").as_deref(),
            Some("false")
        );

        // Enabling the option writes csd_rounded_corners = false to wayfire.ini and reloads true.
        cfg.skip_csd_rounded_corners = true;
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        let app = fs::read_to_string(paths.appearance_ini()).unwrap();
        assert_eq!(
            get_key(&wf, "pixdecor", "csd_rounded_corners").as_deref(),
            Some("false")
        );
        assert_eq!(
            get_key(&app, "geometry", "skip_csd_rounded_corners").as_deref(),
            Some("true")
        );

        let reloaded = load_acrylic_config(&paths);
        assert!(reloaded.skip_csd_rounded_corners);

        // Resetting defaults restores skip_csd_rounded_corners to false.
        let mut reset_cfg = reloaded.clone();
        reset_cfg.reset_active_mode_to_default();
        assert!(!reset_cfg.skip_csd_rounded_corners);

        // Seeding from wayfire.ini when appearance.ini is absent honors csd_rounded_corners = false.
        fs::remove_file(paths.appearance_ini()).unwrap();
        let seeded = load_acrylic_config(&paths);
        assert!(seeded.skip_csd_rounded_corners);
    }
}
