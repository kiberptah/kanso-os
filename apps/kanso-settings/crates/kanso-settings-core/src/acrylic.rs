use crate::fs_util::write_or_plan;
use crate::ini::{get_key, remove_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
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

    pub fn contrasting_fg_hex(self) -> &'static str {
        fn linearize(c: f64) -> f64 {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        let lum =
            0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0721 * linearize(self.b);
        if lum > 0.30 {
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
            Self::Iris => {
                "Default system anchor; refined creative tone without harsh neon saturation"
            }
            Self::Rose => "Expressive warmth without triggering \"error red\" reflexes",
            Self::Amber => "Warm metallic glow on dark smoked glass",
            Self::Copper => "Grounded, editorial warmth on neutral desktops",
            Self::Graphite => "Pure minimalism; lets wallpaper blur supply all the color",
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
            "iris" | "default" => Some(Self::Iris),
            "rose" => Some(Self::Rose),
            "amber" => Some(Self::Amber),
            "copper" => Some(Self::Copper),
            "graphite" => Some(Self::Graphite),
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

pub const DEFAULT_ACCENT_DARK: RgbaColor = AccentPreset::Iris.dark_color();
pub const DEFAULT_ACCENT_LIGHT: RgbaColor = AccentPreset::Iris.light_color();
pub const DEFAULT_ACCENT_COLOR: RgbaColor = DEFAULT_ACCENT_DARK;
pub const FIXED_OUTLINE_WIDTH: f64 = 1.0;
pub const DEFAULT_TOP_BEVEL_WIDTH: f64 = 2.0;
pub const DEFAULT_OUTLINE_DARK: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.160);
pub const DEFAULT_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.180);
pub const DEFAULT_SHELL_OUTLINE_DARK: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.110);
pub const DEFAULT_SHELL_OUTLINE_LIGHT: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.110);
pub const DEFAULT_BEVEL_DARK: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.150);
pub const DEFAULT_BEVEL_LIGHT: RgbaColor = RgbaColor::new(1.000, 1.000, 1.000, 0.150);
pub const DEFAULT_TINT_DARK: RgbaColor = RgbaColor::new(0.000, 0.000, 0.000, 0.000);
pub const DEFAULT_TINT_LIGHT: RgbaColor = RgbaColor::new(0.957, 0.965, 0.980, 0.000);

fn default_true() -> bool {
    true
}

fn default_shell_outline_dark() -> RgbaColor {
    DEFAULT_SHELL_OUTLINE_DARK
}

fn default_shell_outline_light() -> RgbaColor {
    DEFAULT_SHELL_OUTLINE_LIGHT
}

fn default_tint_dark() -> RgbaColor {
    DEFAULT_TINT_DARK
}

fn default_tint_light() -> RgbaColor {
    DEFAULT_TINT_LIGHT
}

/// Derives the unfocused window outline color by dimming the active outline opacity proportionally.
pub fn inactive_outline_for_mode(mode: ThemeMode, active: RgbaColor) -> RgbaColor {
    let ratio = match mode {
        ThemeMode::Dark => 0.090 / 0.160,
        ThemeMode::Light => 0.100 / 0.180,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcrylicConfig {
    pub mode: ThemeMode,
    /// Accent color active in Dark mode (`tokens-dark.css`).
    pub accent_dark: RgbaColor,
    /// Accent color active in Light mode (`tokens-light.css`).
    pub accent_light: RgbaColor,
    /// When true, custom color edits apply identically to both Light and Dark themes.
    pub accent_same_for_both: bool,
    pub kawase_offset: f64,
    pub kawase_iterations: i32,
    pub kawase_degrade: i32,
    pub noise_strength: f64,
    pub vibrancy: f64,
    pub contrast: f64,
    pub tint_color: RgbaColor,
    pub tint_alpha: f64,
    /// Per-theme Acrylic tint RGB + alpha for Dark mode (persisted in `appearance.ini [tint]`).
    #[serde(default = "default_tint_dark")]
    pub tint_dark: RgbaColor,
    /// Per-theme Acrylic tint RGB + alpha for Light mode (persisted in `appearance.ini [tint]`).
    #[serde(default = "default_tint_light")]
    pub tint_light: RgbaColor,
    /// Compositor-level opacity applied live to unfocused, non-exempt windows (0.40..=1.00).
    /// The currently focused (selected) window always stays at 100%.
    pub window_opacity: f64,
    /// Glass surface background opacity in `tokens-*.css`, `pixdecor`, and `foot` (0.00..=1.00).
    pub surface_opacity: f64,
    /// Inner window section opacity (`@kanso_bg_elevated`: cards, sidebars, headers) (0.00..=1.00).
    pub inner_surface_opacity: f64,
    pub corner_radius: i32,
    pub shadow_radius: i32,
    /// Whether the 1px rounded window outline is enabled (`pixdecor/outline_width = 1.0` vs `0.0`).
    pub outline_enabled: bool,
    /// Window outline RGB + active opacity for Dark mode.
    pub outline_dark: RgbaColor,
    /// Window outline RGB + active opacity for Light mode.
    pub outline_light: RgbaColor,
    /// When true, custom outline color edits apply identically to both Light and Dark themes.
    pub outline_same_for_both: bool,
    /// Whether the 1px outer outline on the taskbar, launcher, widgets, and popups is enabled.
    #[serde(default = "default_true")]
    pub shell_outline_enabled: bool,
    /// When true, Shell Outline mirrors Window Outline's toggle, color, and opacity.
    #[serde(default)]
    pub shell_outline_follow_window: bool,
    /// Shell outline RGB + opacity for Dark mode (`@kanso_shell_outline`).
    #[serde(default = "default_shell_outline_dark")]
    pub shell_outline_dark: RgbaColor,
    /// Shell outline RGB + opacity for Light mode (`@kanso_shell_outline`).
    #[serde(default = "default_shell_outline_light")]
    pub shell_outline_light: RgbaColor,
    /// When true, custom shell outline color edits apply identically to both Light and Dark themes.
    #[serde(default)]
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

impl AcrylicConfig {
    pub fn kanso_default(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                mode,
                accent_dark: DEFAULT_ACCENT_DARK,
                accent_light: DEFAULT_ACCENT_LIGHT,
                accent_same_for_both: false,
                kawase_offset: 2.00,
                kawase_iterations: 3,
                kawase_degrade: 3,
                noise_strength: 0.020,
                vibrancy: 0.25,
                contrast: 1.00,
                tint_color: RgbaColor::new(0.000, 0.000, 0.000, 1.0),
                tint_alpha: 0.00,
                tint_dark: DEFAULT_TINT_DARK,
                tint_light: DEFAULT_TINT_LIGHT,
                window_opacity: 1.00,
                surface_opacity: 0.50,
                inner_surface_opacity: 0.35,
                corner_radius: 20,
                shadow_radius: 12,
                outline_enabled: false,
                outline_dark: DEFAULT_OUTLINE_DARK,
                outline_light: DEFAULT_OUTLINE_LIGHT,
                outline_same_for_both: false,
                shell_outline_enabled: true,
                shell_outline_follow_window: false,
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
            },
            ThemeMode::Light => Self {
                mode,
                accent_dark: DEFAULT_ACCENT_DARK,
                accent_light: DEFAULT_ACCENT_LIGHT,
                accent_same_for_both: false,
                kawase_offset: 2.00,
                kawase_iterations: 3,
                kawase_degrade: 3,
                noise_strength: 0.020,
                vibrancy: 0.25,
                contrast: 1.00,
                tint_color: RgbaColor::new(0.957, 0.965, 0.980, 1.0),
                tint_alpha: 0.00,
                tint_dark: DEFAULT_TINT_DARK,
                tint_light: DEFAULT_TINT_LIGHT,
                window_opacity: 1.00,
                surface_opacity: 0.50,
                inner_surface_opacity: 0.35,
                corner_radius: 20,
                shadow_radius: 12,
                outline_enabled: false,
                outline_dark: DEFAULT_OUTLINE_DARK,
                outline_light: DEFAULT_OUTLINE_LIGHT,
                outline_same_for_both: false,
                shell_outline_enabled: true,
                shell_outline_follow_window: false,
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
            },
        }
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
        match self.mode {
            ThemeMode::Dark => self.tint_dark,
            ThemeMode::Light => self.tint_light,
        }
    }

    pub fn sync_active_tint_to_modes(&mut self) {
        let combined = self.tint_color.with_alpha(self.tint_alpha.clamp(0.0, 1.0));
        match self.mode {
            ThemeMode::Dark => self.tint_dark = combined,
            ThemeMode::Light => self.tint_light = combined,
        }
    }

    pub fn set_active_tint_color(&mut self, color: RgbaColor) {
        self.tint_color = color.with_alpha(1.0);
        self.sync_active_tint_to_modes();
    }

    pub fn set_active_tint_alpha(&mut self, alpha: f64) {
        self.tint_alpha = alpha.clamp(0.0, 1.0);
        self.sync_active_tint_to_modes();
    }

    pub fn apply_preset(&mut self, preset: AcrylicPreset) {
        let base = Self::kanso_default(self.mode);
        self.tint_color = base.tint_color;
        match preset {
            AcrylicPreset::Subtle => {
                self.kawase_offset = 1.4;
                self.kawase_iterations = 2;
                self.kawase_degrade = 2;
                self.noise_strength = 0.012;
                self.vibrancy = 0.12;
                self.contrast = 1.00;
                self.tint_alpha = 0.00;
                self.window_opacity = 1.00;
                self.surface_opacity = 0.84;
                self.inner_surface_opacity = 0.35;
                self.translucent_app_alpha = 0.94;
            }
            AcrylicPreset::Standard => {
                self.kawase_offset = base.kawase_offset;
                self.kawase_iterations = base.kawase_iterations;
                self.kawase_degrade = base.kawase_degrade;
                self.noise_strength = base.noise_strength;
                self.vibrancy = base.vibrancy;
                self.contrast = base.contrast;
                self.tint_alpha = base.tint_alpha;
                self.window_opacity = base.window_opacity;
                self.surface_opacity = base.surface_opacity;
                self.inner_surface_opacity = base.inner_surface_opacity;
                self.translucent_app_alpha = base.translucent_app_alpha;
            }
            AcrylicPreset::Performance => {
                self.kawase_offset = 0.0;
                self.kawase_iterations = 0;
                self.kawase_degrade = 3;
                self.noise_strength = 0.0;
                self.vibrancy = 0.0;
                self.contrast = 1.0;
                self.tint_alpha = 0.0;
                self.window_opacity = 1.00;
                self.surface_opacity = 1.00;
                self.inner_surface_opacity = 1.00;
                self.translucent_app_alpha = 1.00;
            }
        }
        self.sync_active_tint_to_modes();
    }

    /// Detects whether current Acrylic/opacity values match one of the built-in presets.
    pub fn detect_preset(&self) -> Option<AcrylicPreset> {
        let eq = |a: f64, b: f64| (a - b).abs() < 0.015;
        for preset in AcrylicPreset::ALL {
            let mut probe = self.clone();
            probe.apply_preset(preset);
            if eq(self.kawase_offset, probe.kawase_offset)
                && self.kawase_iterations == probe.kawase_iterations
                && self.kawase_degrade == probe.kawase_degrade
                && (self.noise_strength - probe.noise_strength).abs() < 0.0025
                && eq(self.vibrancy, probe.vibrancy)
                && eq(self.contrast, probe.contrast)
                && eq(self.tint_alpha, probe.tint_alpha)
                && eq(self.window_opacity, probe.window_opacity)
                && eq(self.surface_opacity, probe.surface_opacity)
                && eq(self.inner_surface_opacity, probe.inner_surface_opacity)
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
            fg_text: RgbaColor::new(0.094, 0.094, 0.094, 0.600),
            bg_text: RgbaColor::new(0.380, 0.380, 0.380, 0.600),
            button: RgbaColor::new(0.094, 0.094, 0.094, 0.87),
            shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.340),
            inactive_shadow: RgbaColor::new(0.000, 0.000, 0.000, 0.200),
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
popover.background,\n\
menu,\n\
.context-menu,\n\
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

/// Loads current Acrylic & `pixdecor` values from `wayfire.ini` (migration/fallback seed),
/// `appearance.ini` (canonical Kanso appearance overrides), and `tokens-*.css`.
pub fn load_acrylic_config(paths: &KansoPaths) -> AcrylicConfig {
    let mode = read_theme_mode(paths);
    let mut cfg = AcrylicConfig::kanso_default(mode);

    // 1. Seed from wayfire.ini first so pre-existing user / skel Wayfire configs migrate cleanly.
    if let Ok(wf_text) = fs::read_to_string(paths.wayfire_ini()) {
        if let Some(v) = get_key(&wf_text, "blur", "kawase_offset").and_then(|s| s.parse().ok()) {
            cfg.kawase_offset = v;
        }
        if let Some(v) = get_key(&wf_text, "blur", "kawase_iterations").and_then(|s| s.parse().ok())
        {
            cfg.kawase_iterations = v;
        }
        if let Some(v) = get_key(&wf_text, "blur", "kawase_degrade").and_then(|s| s.parse().ok()) {
            cfg.kawase_degrade = v;
        }
        if let Some(v) = get_key(&wf_text, "blur", "noise_strength").and_then(|s| s.parse().ok()) {
            cfg.noise_strength = v;
        }
        if let Some(v) = get_key(&wf_text, "blur", "vibrancy").and_then(|s| s.parse().ok()) {
            cfg.vibrancy = v;
        }
        if let Some(v) = get_key(&wf_text, "blur", "contrast").and_then(|s| s.parse().ok()) {
            cfg.contrast = v;
        }
        if let Some(c) =
            get_key(&wf_text, "blur", "tint_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.tint_color = c.with_alpha(1.0);
        }
        if let Some(v) = get_key(&wf_text, "blur", "tint_alpha").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.tint_alpha = v.clamp(0.0, 1.0);
        }
        cfg.sync_active_tint_to_modes();

        if let Some(v) = get_key(&wf_text, "pixdecor", "rounded_corner_radius")
            .and_then(|s| s.parse::<i32>().ok())
        {
            cfg.corner_radius = v.clamp(0, 20);
        }
        if let Some(v) = get_key(&wf_text, "pixdecor", "shadow_radius").and_then(|s| s.parse().ok())
        {
            cfg.shadow_radius = v;
        }
        if let Some(v) =
            get_key(&wf_text, "pixdecor", "outline_width").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.outline_enabled = v > 0.001;
        }
        if let Some(c) = get_key(&wf_text, "pixdecor", "outline_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            match mode {
                ThemeMode::Dark => cfg.outline_dark = c,
                ThemeMode::Light => cfg.outline_light = c,
            }
        }
        if let Some(v) =
            get_key(&wf_text, "pixdecor", "top_bevel_width").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.bevel_enabled = v > 0.001;
        }
        if let Some(c) = get_key(&wf_text, "pixdecor", "top_bevel_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            match mode {
                ThemeMode::Dark => cfg.bevel_dark = c,
                ThemeMode::Light => cfg.bevel_light = c,
            }
        }
        if let Some(rule) = get_key(&wf_text, "window-rules", "rule_kanso_window_opacity") {
            if let Some(alpha) = parse_rule_alpha(&rule) {
                cfg.window_opacity = alpha.clamp(0.40, 1.00);
            }
        }
        if let Some(expr) = get_key(&wf_text, "blur", "opaque_views") {
            let trimmed = expr.trim();
            if trimmed.eq_ignore_ascii_case("none") || trimmed.is_empty() {
                cfg.opaque_apps.clear();
            } else {
                cfg.opaque_apps = parse_rule_app_ids(trimmed);
            }
        } else if let Some(rule) = get_key(&wf_text, "window-rules", "rule_media_opaque") {
            let parsed = parse_rule_app_ids(&rule);
            if !parsed.is_empty() {
                cfg.opaque_apps = parsed;
            }
        }
        if let Some(rule) = get_key(&wf_text, "window-rules", "rule_electron_acrylic") {
            let parsed = parse_rule_app_ids(&rule);
            if !parsed.is_empty() {
                cfg.translucent_apps = parsed;
            }
            if let Some(alpha) = parse_rule_alpha(&rule) {
                cfg.translucent_app_alpha = alpha.clamp(0.40, 1.00);
            }
        }
    }

    // 2. Apply canonical persisted per-theme preferences from appearance.ini on top.
    if let Ok(app_ini) = fs::read_to_string(paths.appearance_ini()) {
        if let Some(v) =
            get_key(&app_ini, "geometry", "corner_radius").and_then(|s| s.parse::<i32>().ok())
        {
            cfg.corner_radius = v.clamp(0, 20);
        }
        if let Some(v) =
            get_key(&app_ini, "opacity", "unfocused_window_opacity").and_then(|s| s.parse().ok())
        {
            cfg.window_opacity = f64::clamp(v, 0.40, 1.00);
        }
        if let Some(b) =
            get_key(&app_ini, "accent", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.accent_same_for_both = b;
        }
        let mut saw_active_tint = false;
        if let Some(c) =
            get_key(&app_ini, "tint", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.tint_dark = c.with_alpha(cfg.tint_dark.a);
            if mode == ThemeMode::Dark {
                saw_active_tint = true;
            }
        }
        if let Some(a) = get_key(&app_ini, "tint", "dark_alpha").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.tint_dark.a = a.clamp(0.0, 1.0);
            if mode == ThemeMode::Dark {
                saw_active_tint = true;
            }
        }
        if let Some(c) =
            get_key(&app_ini, "tint", "light_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.tint_light = c.with_alpha(cfg.tint_light.a);
            if mode == ThemeMode::Light {
                saw_active_tint = true;
            }
        }
        if let Some(a) =
            get_key(&app_ini, "tint", "light_alpha").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.tint_light.a = a.clamp(0.0, 1.0);
            if mode == ThemeMode::Light {
                saw_active_tint = true;
            }
        }
        if saw_active_tint {
            let active_tint = cfg.active_tint();
            cfg.tint_color = active_tint.with_alpha(1.0);
            cfg.tint_alpha = active_tint.a.clamp(0.0, 1.0);
        }
        if let Some(b) = get_key(&app_ini, "outline", "enabled").and_then(|v| parse_ini_bool(&v)) {
            cfg.outline_enabled = b;
        }
        if let Some(c) =
            get_key(&app_ini, "outline", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.outline_dark = c.with_alpha(cfg.outline_dark.a);
        }
        if let Some(a) =
            get_key(&app_ini, "outline", "dark_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.outline_dark.a = a.clamp(0.0, 1.0);
        }
        if let Some(c) = get_key(&app_ini, "outline", "light_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.outline_light = c.with_alpha(cfg.outline_light.a);
        }
        if let Some(a) =
            get_key(&app_ini, "outline", "light_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.outline_light.a = a.clamp(0.0, 1.0);
        }
        if let Some(b) =
            get_key(&app_ini, "outline", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.outline_same_for_both = b;
        }
        if let Some(b) =
            get_key(&app_ini, "shell_outline", "follow_window").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_follow_window = b;
        }
        if let Some(b) =
            get_key(&app_ini, "shell_outline", "enabled").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_enabled = b;
        }
        if let Some(c) = get_key(&app_ini, "shell_outline", "dark_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.shell_outline_dark = c.with_alpha(cfg.shell_outline_dark.a);
        }
        if let Some(a) =
            get_key(&app_ini, "shell_outline", "dark_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.shell_outline_dark.a = a.clamp(0.0, 1.0);
        }
        if let Some(c) = get_key(&app_ini, "shell_outline", "light_color")
            .and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.shell_outline_light = c.with_alpha(cfg.shell_outline_light.a);
        }
        if let Some(a) =
            get_key(&app_ini, "shell_outline", "light_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.shell_outline_light.a = a.clamp(0.0, 1.0);
        }
        if let Some(b) =
            get_key(&app_ini, "shell_outline", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.shell_outline_same_for_both = b;
        }
        if let Some(b) = get_key(&app_ini, "bevel", "enabled").and_then(|v| parse_ini_bool(&v)) {
            cfg.bevel_enabled = b;
        }
        if let Some(c) =
            get_key(&app_ini, "bevel", "dark_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.bevel_dark = c.with_alpha(cfg.bevel_dark.a);
        }
        if let Some(a) =
            get_key(&app_ini, "bevel", "dark_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.bevel_dark.a = a.clamp(0.0, 1.0);
        }
        if let Some(c) =
            get_key(&app_ini, "bevel", "light_color").and_then(|s| RgbaColor::from_wayfire_str(&s))
        {
            cfg.bevel_light = c.with_alpha(cfg.bevel_light.a);
        }
        if let Some(a) =
            get_key(&app_ini, "bevel", "light_opacity").and_then(|s| s.parse::<f64>().ok())
        {
            cfg.bevel_light.a = a.clamp(0.0, 1.0);
        }
        if let Some(b) =
            get_key(&app_ini, "bevel", "same_for_both").and_then(|v| parse_ini_bool(&v))
        {
            cfg.bevel_same_for_both = b;
        }
    }

    if let Ok(dark_css) = fs::read_to_string(paths.tokens_dark_css()) {
        if let Some(accent) = read_token_color(&dark_css, "kanso_accent") {
            cfg.accent_dark = accent.with_alpha(1.0);
        }
        if mode == ThemeMode::Dark {
            if let Some(alpha) = read_token_alpha(&dark_css, "kanso_bg") {
                cfg.surface_opacity = alpha.clamp(0.00, 1.00);
            }
            if let Some(inner) = read_token_alpha(&dark_css, "kanso_bg_elevated") {
                cfg.inner_surface_opacity = inner.clamp(0.00, 1.00);
            }
        }
    }

    if let Ok(light_css) = fs::read_to_string(paths.tokens_light_css()) {
        if let Some(accent) = read_token_color(&light_css, "kanso_accent") {
            cfg.accent_light = accent.with_alpha(1.0);
        }
        if mode == ThemeMode::Light {
            if let Some(alpha) = read_token_alpha(&light_css, "kanso_bg") {
                cfg.surface_opacity = alpha.clamp(0.00, 1.00);
            }
            if let Some(inner) = read_token_alpha(&light_css, "kanso_bg_elevated") {
                cfg.inner_surface_opacity = inner.clamp(0.00, 1.00);
            }
        }
    }

    cfg
}

/// Applies `AcrylicConfig` atomically to `wayfire.ini`, `appearance.ini`, `tokens-dark.css` /
/// `tokens-light.css`, `foot`, `Kvantum`, `hyprlock`, GTK live theme, and live shell daemons.
pub fn apply_acrylic_config(
    paths: &KansoPaths,
    cfg: &AcrylicConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    apply_appearance_pipeline(paths, cfg, false, dry_run)
}

fn apply_appearance_pipeline(
    paths: &KansoPaths,
    cfg_in: &AcrylicConfig,
    mode_switch: bool,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut cfg = cfg_in.clone();
    cfg.sync_active_tint_to_modes();
    let mut actions = Vec::new();

    let bg_alpha = cfg.surface_opacity.clamp(0.00, 1.00);
    let inner_alpha = cfg.inner_surface_opacity.clamp(0.00, 1.00);
    let win_alpha = cfg.window_opacity.clamp(0.40, 1.00);
    let translucent_alpha = cfg.translucent_app_alpha.clamp(0.40, 1.00);
    let corner_radius = cfg.corner_radius.clamp(0, 20);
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
    let icon_theme = match cfg.mode {
        ThemeMode::Dark => "Kanso-Dark",
        ThemeMode::Light => "Kanso-Light",
    };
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

    // 1. Update ~/.config/wayfire.ini ([core], [expo], [blur], [pixdecor], [scale], [window-rules], [autostart])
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
                format!("{:.2}", cfg.kawase_offset.clamp(0.0, 10.0)),
            ),
            (
                "kawase_iterations".to_string(),
                cfg.kawase_iterations.clamp(0, 6).to_string(),
            ),
            (
                "kawase_degrade".to_string(),
                cfg.kawase_degrade.clamp(1, 6).to_string(),
            ),
            (
                "noise_strength".to_string(),
                format!("{:.3}", cfg.noise_strength.clamp(0.0, 0.2)),
            ),
            (
                "vibrancy".to_string(),
                format!("{:.2}", cfg.vibrancy.clamp(-1.0, 2.0)),
            ),
            (
                "contrast".to_string(),
                format!("{:.2}", cfg.contrast.clamp(0.5, 2.0)),
            ),
            (
                "tint_color".to_string(),
                cfg.tint_color.with_alpha(1.0).to_wayfire_str(),
            ),
            (
                "tint_alpha".to_string(),
                format!("{:.2}", cfg.tint_alpha.clamp(0.0, 1.0)),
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
            ("border_size".to_string(), "0".to_string()),
            ("outline_width".to_string(), format!("{:.1}", outline_width)),
            (
                "top_bevel_width".to_string(),
                format!("{:.1}", top_bevel_width),
            ),
            ("shadow_radius".to_string(), shadow_radius.to_string()),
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
    // surface_opacity (exact 0.900 Dark / 0.930 Light at default 0.50; crisper in Opaque mode)
    // while keeping border_color as a structural hairline divider.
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
                "0.000 0.000 0.000 0.160",
                "0.000 0.000 0.000 0.140",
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

    // 2. Persist canonical per-theme appearance state in ~/.config/kanso/appearance.ini
    let app_ini_path = paths.appearance_ini();
    let existing_app_ini = fs::read_to_string(&app_ini_path).unwrap_or_default();
    let bool_str = |b: bool| if b { "true" } else { "false" }.to_string();
    let corner_radius = cfg.corner_radius.clamp(0, 20);
    let shell_radius = derive_shell_radius(corner_radius);
    let app_updates = BTreeMap::from([
        (
            "geometry".to_string(),
            BTreeMap::from([
                ("corner_radius".to_string(), corner_radius.to_string()),
                ("shell_radius".to_string(), shell_radius.to_string()),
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
            "accent".to_string(),
            BTreeMap::from([(
                "same_for_both".to_string(),
                bool_str(cfg.accent_same_for_both),
            )]),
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

    // 3. Render pure neutral grayscale tokens + per-theme Accent/Outline/Bevel into tokens-dark.css & tokens-light.css
    let (bar_alpha, popover_alpha) = derived_token_alphas(bg_alpha);
    let mut active_tokens_changed = false;

    for (mode, token_path, accent, outline, bevel) in [
        (
            ThemeMode::Dark,
            paths.tokens_dark_css(),
            cfg.accent_dark,
            cfg.outline_dark,
            cfg.bevel_dark,
        ),
        (
            ThemeMode::Light,
            paths.tokens_light_css(),
            cfg.accent_light,
            cfg.outline_light,
            cfg.bevel_light,
        ),
    ] {
        if token_path.is_file() || mode_switch {
            let existing = fs::read_to_string(&token_path).unwrap_or_default();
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
                bg_alpha,
                inner_alpha,
                bar_alpha,
                popover_alpha,
                accent,
                eff_outline,
                eff_shell_outline,
                eff_bevel,
                eff_bevel_inactive,
            );
            if mode == cfg.mode && existing != next {
                active_tokens_changed = true;
            }
            actions.push(write_or_plan(&token_path, &next, dry_run)?);
        }
    }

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

    // 3b. Render generated shell/popover geometry stylesheet (~/.config/kanso/geometry.css)
    let geometry_path = paths.geometry_css();
    let next_geometry = render_geometry_css(corner_radius);
    let existing_geometry = fs::read_to_string(&geometry_path).ok();
    let geometry_changed = existing_geometry.as_deref() != Some(next_geometry.as_str());
    if geometry_changed || !geometry_path.is_file() {
        actions.push(write_or_plan(&geometry_path, &next_geometry, dry_run)?);
    }

    // 4. Keep Foot terminal palette & background alpha synced with Glass Surface Opacity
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
    let foot_alpha = if bg_alpha >= 0.995 {
        1.00
    } else if bg_alpha <= 0.005 {
        0.00
    } else {
        bg_alpha.clamp(0.00, 0.99)
    };
    for (foot_path, section) in [
        (paths.foot_theme_dark(), "colors-dark"),
        (paths.foot_theme_light(), "colors-light"),
    ] {
        if foot_path.is_file() {
            let text = fs::read_to_string(&foot_path)?;
            let foot_updates = BTreeMap::from([(
                section.to_string(),
                BTreeMap::from([("alpha".to_string(), format!("{foot_alpha:.2}"))]),
            )]);
            let next = update_sections(&text, &foot_updates, false);
            actions.push(write_or_plan(&foot_path, &next, dry_run)?);
        }
    }

    // 4b. Keep Qt5ct, Qt6ct & Kvantum active theme, opacity, and accent colors synced
    if mode_switch {
        for qt_path in [paths.qt5ct_conf(), paths.qt6ct_conf()] {
            if qt_path.is_file() {
                let text = fs::read_to_string(&qt_path)?;
                let qt_updates = BTreeMap::from([(
                    "Appearance".to_string(),
                    BTreeMap::from([
                        ("icon_theme".to_string(), icon_theme.to_string()),
                        ("style".to_string(), "kvantum".to_string()),
                    ]),
                )]);
                let next = update_sections(&text, &qt_updates, false);
                actions.push(write_or_plan(&qt_path, &next, dry_run)?);
            }
        }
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
    let kvantum_reduce_pct = if bg_alpha >= 0.995 {
        0
    } else {
        ((1.0 - bg_alpha) * 100.0).round().clamp(0.0, 100.0) as u32
    };
    for (dark, theme_name, accent) in [
        (true, "KansoAcrylicDark", cfg.accent_dark),
        (false, "KansoAcrylicLight", cfg.accent_light),
    ] {
        let user_dir = paths.kvantum_user_theme_dir(dark);
        let sys_dir = paths.kvantum_system_theme_dir(dark);
        let user_cfg = user_dir.join(format!("{theme_name}.kvconfig"));
        let sys_cfg = sys_dir.join(format!("{theme_name}.kvconfig"));
        let source_text = if user_cfg.is_file() {
            Some(fs::read_to_string(&user_cfg)?)
        } else if sys_cfg.is_file() {
            Some(fs::read_to_string(&sys_cfg)?)
        } else {
            None
        };
        if let Some(existing) = source_text {
            let next = sync_kvantum_theme_kvconfig(&existing, kvantum_reduce_pct, accent);
            actions.push(write_or_plan(&user_cfg, &next, dry_run)?);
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

    // 4c. Keep Hyprlock palette, blur tuning, accent check_color, and default wallpaper synced
    let mut swapped_default_wallpaper = mode_switch;
    let hyprlock_path = paths.hyprlock_conf();
    if hyprlock_path.is_file() {
        let existing_hypr = fs::read_to_string(&hyprlock_path)?;
        let (next_hypr, swapped) = sync_hyprlock_conf(&existing_hypr, &cfg, paths, mode_switch);
        swapped_default_wallpaper = swapped;
        if next_hypr != existing_hypr || mode_switch {
            actions.push(write_or_plan(&hyprlock_path, &next_hypr, dry_run)?);
        }
    }

    // 5. Write GTK3/GTK4 theme wrapper & settings.ini BEFORE dispatching any live notifications
    let current_gtk_theme = read_current_gtk_theme(paths);
    let gtk_theme_matches_mode = match cfg.mode {
        ThemeMode::Dark => {
            current_gtk_theme == "Kanso-a-dark" || current_gtk_theme == "Kanso-b-dark"
        }
        ThemeMode::Light => current_gtk_theme == "Kanso-a" || current_gtk_theme == "Kanso-b",
    };
    let should_reload_gtk =
        mode_switch || active_tokens_changed || geometry_changed || !gtk_theme_matches_mode;
    let mut live_gtk_target: Option<(&'static str, &'static str)> = None;
    if should_reload_gtk {
        actions.extend(ensure_kanso_gtk_themes(paths, dry_run)?);
        let next_theme = next_kanso_gtk_theme(&current_gtk_theme, cfg.mode);
        let gnome_accent = nearest_gnome_accent_color(cfg.active_accent());

        let mut settings_map = BTreeMap::from([
            ("gtk-theme-name".to_string(), next_theme.to_string()),
            (
                "gtk-application-prefer-dark-theme".to_string(),
                "0".to_string(),
            ),
        ]);
        if mode_switch {
            settings_map.insert("gtk-icon-theme-name".to_string(), icon_theme.to_string());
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

    // 6. All file writes are complete — now notify live GTK/portal, shell daemons, wallpaper & Wayfire IPC
    let default_wall = paths.default_wallpaper(cfg.mode == ThemeMode::Dark);
    let notify_settings_daemon =
        mode_switch && env::var("KANSO_SETTINGS_INTERNAL").as_deref() != Ok("1");

    if dry_run {
        if let Some((gnome_accent, next_theme)) = live_gtk_target {
            if mode_switch {
                actions.push(format!(
                    "[DRY-RUN] exec gsettings set org.gnome.desktop.interface color-scheme {portal_scheme}"
                ));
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
        if swapped_default_wallpaper {
            actions.push(format!(
                "[DRY-RUN] exec awww img {} --transition-type fade --transition-duration 0.5",
                default_wall.display()
            ));
        }
        actions.push(format!(
            "[DRY-RUN] ipc wayfire wf/alpha/set-view-alpha (unfocused={win_alpha:.2}, focused=1.00, translucent_app_alpha={translucent_alpha:.2})"
        ));
    } else if paths.is_live_home() {
        if let Some((gnome_accent, next_theme)) = live_gtk_target {
            if mode_switch {
                if !apply_dconf_full_interface_batch(
                    portal_scheme,
                    gnome_accent,
                    icon_theme,
                    next_theme,
                ) {
                    for (key, val) in [
                        ("color-scheme", portal_scheme),
                        ("accent-color", gnome_accent),
                        ("icon-theme", icon_theme),
                        ("gtk-theme", next_theme),
                    ] {
                        let _ = Command::new("gsettings")
                            .args(["set", "org.gnome.desktop.interface", key, val])
                            .status();
                    }
                }
            } else if !apply_dconf_interface_batch(gnome_accent, next_theme) {
                for (key, val) in [("accent-color", gnome_accent), ("gtk-theme", next_theme)] {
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

        if swapped_default_wallpaper {
            let wp_str = default_wall.display().to_string();
            let _ = Command::new("awww")
                .args([
                    "img",
                    &wp_str,
                    "--transition-type",
                    "fade",
                    "--transition-duration",
                    "0.5",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|mut c| {
                    let _ = std::thread::Builder::new()
                        .name("kanso-awww-reaper".into())
                        .spawn(move || {
                            let _ = c.wait();
                        });
                });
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

fn discover_wayfire_socket() -> Option<PathBuf> {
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
    None
}

fn write_ipc_frame(stream: &mut UnixStream, payload: &Value) -> io::Result<()> {
    let raw = serde_json::to_vec(payload).map_err(io::Error::other)?;
    let len_bytes = (raw.len() as u32).to_le_bytes();
    stream.write_all(&len_bytes)?;
    stream.write_all(&raw)?;
    Ok(())
}

fn read_ipc_frame(stream: &mut UnixStream) -> io::Result<Value> {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let resp_len = u32::from_le_bytes(hdr) as usize;
    if resp_len > 16 * 1024 * 1024 {
        return Err(io::Error::other("Wayfire IPC response exceeded size limit"));
    }
    let mut buf = vec![0u8; resp_len];
    stream.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(io::Error::other)
}

fn wayfire_ipc_call(sock_path: &Path, method: &str, data: Option<Value>) -> io::Result<Value> {
    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;

    let payload = match data {
        Some(d) => json!({ "method": method, "data": d }),
        None => json!({ "method": method }),
    };
    write_ipc_frame(&mut stream, &payload)?;
    read_ipc_frame(&mut stream)
}

/// Applies explicit compositor opacity live to all currently mapped Wayfire toplevel windows,
/// keeping the focused (selected) window, fullscreen views, and exempt apps at 100%.
pub fn apply_live_window_opacity_ipc(cfg: &AcrylicConfig) -> io::Result<()> {
    let Some(sock) = discover_wayfire_socket() else {
        return Ok(());
    };
    let views_val = wayfire_ipc_call(&sock, "window-rules/list-views", None)?;
    let Some(views) = views_val.as_array() else {
        return Ok(());
    };

    for v in views {
        let mapped = v.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        let view_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        if !mapped || view_type != "toplevel" {
            continue;
        }
        let Some(id) = v.get("id").and_then(Value::as_i64) else {
            continue;
        };
        let activated = v.get("activated").and_then(Value::as_bool).unwrap_or(false);
        let fullscreen = v
            .get("fullscreen")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let app_id = v.get("app-id").and_then(Value::as_str).unwrap_or("");

        let target = compute_view_target_alpha(cfg, activated, fullscreen, app_id);
        let _ = wayfire_ipc_call(
            &sock,
            "wf/alpha/set-view-alpha",
            Some(json!({ "view-id": id, "alpha": target })),
        );
    }

    Ok(())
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
    let Some(sock) = discover_wayfire_socket() else {
        return Ok(());
    };
    let pid_file = watcher_pid_file();
    if let Some(p) = &pid_file {
        let _ = fs::write(p, format!("{}\n", std::process::id()));
    }

    // Apply current settings once on startup
    let initial = load_acrylic_config(paths);
    let _ = apply_live_window_opacity_ipc(&initial);

    let mut events_stream = UnixStream::connect(&sock)?;
    events_stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    events_stream.set_read_timeout(None)?;

    let subscribe = json!({
        "method": "window-rules/events/watch",
        "data": {
            "events": ["view-focused", "view-mapped", "view-fullscreen"]
        }
    });
    write_ipc_frame(&mut events_stream, &subscribe)?;
    let _ack = read_ipc_frame(&mut events_stream)?;

    while let Ok(_event) = read_ipc_frame(&mut events_stream) {
        let cfg = load_acrylic_config(paths);
        let _ = apply_live_window_opacity_ipc(&cfg);
    }

    if let Some(p) = &pid_file {
        let _ = fs::remove_file(p);
    }
    Ok(())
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
@import url(\"../../../../../.config/kanso/tokens-dark.css\");\n\
@import url(\"../../../../../.config/kanso/{gtk_ver}.css\");\n\
@import url(\"../../../../../.config/kanso/geometry.css\");\n"
                );
                let light_css = format!(
                    "@import url(\"file:///usr/share/themes/adw-gtk3/{gtk_ver}/gtk.css\");\n\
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
/// preserving per-mode accent, tint, outline, bevel, blur tuning, and custom wallpapers.
pub fn switch_theme_mode(
    paths: &KansoPaths,
    mode: ThemeMode,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut cfg = load_acrylic_config(paths);
    cfg.sync_active_tint_to_modes();
    cfg.mode = mode;
    let target_tint = cfg.active_tint();
    cfg.tint_color = target_tint.with_alpha(1.0);
    cfg.tint_alpha = target_tint.a.clamp(0.0, 1.0);
    apply_appearance_pipeline(paths, &cfg, true, dry_run)
}

/// Sets desktop wallpaper via `awww` and updates `hyprlock.conf` background path.
pub fn apply_wallpaper(
    paths: &KansoPaths,
    wallpaper: &Path,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let wp_str = wallpaper.display().to_string();

    let hyprlock_path = paths.hyprlock_conf();
    if hyprlock_path.is_file() {
        let text = fs::read_to_string(&hyprlock_path)?;
        let mut updated = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("path") && trimmed.contains('=') {
                let indent = &line[..line.len() - trimmed.len()];
                updated.push(format!("{indent}path = {wp_str}"));
            } else {
                updated.push(line.to_string());
            }
        }
        let mut out = updated.join("\n");
        out.push('\n');
        actions.push(write_or_plan(&hyprlock_path, &out, dry_run)?);
    }

    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec awww img {wp_str} --transition-type fade --transition-duration 0.5"
        ));
    } else if paths.is_live_home() {
        let _ = Command::new("awww")
            .args([
                "img",
                &wp_str,
                "--transition-type",
                "fade",
                "--transition-duration",
                "0.5",
            ])
            .status();
        actions.push(format!("[WALLPAPER] {wp_str}"));
    }

    Ok(actions)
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

fn derived_token_alphas(bg_alpha: f64) -> (f64, f64) {
    if bg_alpha >= 0.995 {
        (1.00, 1.00)
    } else {
        let clamped = bg_alpha.clamp(0.00, 0.99);
        (clamped, clamped)
    }
}

/// Updates `[%General]` opacity keys and `[GeneralColors]` accent keys in a Kvantum `.kvconfig`
/// while preserving `key=value` formatting.
pub fn sync_kvantum_theme_kvconfig(text: &str, reduce_pct: u32, accent: RgbaColor) -> String {
    let translucent = if reduce_pct > 0 { "true" } else { "false" };
    let reduce_val = reduce_pct.min(100).to_string();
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
            out.push(format!("reduce_window_opacity={reduce_val}"));
            *seen_window = true;
        }
        if !*seen_menu {
            out.push(format!("reduce_menu_opacity={reduce_val}"));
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
/// and (on mode switches when using a built-in default wallpaper) background `path`.
/// Returns `(updated_text, swapped_default_wallpaper)`.
pub fn sync_hyprlock_conf(
    text: &str,
    cfg: &AcrylicConfig,
    paths: &KansoPaths,
    swap_default_wallpaper: bool,
) -> (String, bool) {
    let default_dark = paths.default_wallpaper(true).display().to_string();
    let default_light = paths.default_wallpaper(false).display().to_string();
    let target_wall = paths
        .default_wallpaper(cfg.mode == ThemeMode::Dark)
        .display()
        .to_string();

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
    let is_default_wall = current_wall.is_empty()
        || current_wall == default_dark
        || current_wall == default_light
        || current_wall == "/usr/share/backgrounds/kanso/kanso-dark.png"
        || current_wall == "/usr/share/backgrounds/kanso/kanso-light.png";
    let should_swap_wall = swap_default_wallpaper && is_default_wall;

    let bg_alpha = cfg.surface_opacity.clamp(0.0, 1.0);
    let (ar, ag, ab) = cfg.active_accent().to_rgb_u8();
    let (label_color, inner_color, outer_color, font_color) = match cfg.mode {
        ThemeMode::Dark => {
            let ia = (0.62 + 0.20 * bg_alpha).clamp(0.62, 0.82);
            (
                "rgba(242, 242, 242, 0.95)".to_string(),
                format!("rgba(22, 22, 22, {ia:.2})"),
                "rgba(255, 255, 255, 0.16)".to_string(),
                "rgba(242, 242, 242, 0.96)".to_string(),
            )
        }
        ThemeMode::Light => {
            let ia = (0.68 + 0.20 * bg_alpha).clamp(0.68, 0.88);
            (
                "rgba(24, 24, 24, 0.95)".to_string(),
                format!("rgba(246, 246, 246, {ia:.2})"),
                "rgba(0, 0, 0, 0.16)".to_string(),
                "rgba(24, 24, 24, 0.96)".to_string(),
            )
        }
    };
    let check_color = format!("rgba({ar}, {ag}, {ab}, 0.90)");
    let blur_passes = cfg.kawase_iterations.clamp(0, 6).to_string();
    let noise_val = format!("{:.3}", cfg.noise_strength.clamp(0.0, 0.2));
    let contrast_val = format!("{:.2}", cfg.contrast.clamp(0.5, 2.0));
    let vibrancy_val = format!("{:.2}", cfg.vibrancy.clamp(-1.0, 2.0));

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
    (rendered, should_swap_wall)
}

/// Renders the default Acrylic design tokens CSS for `mode` directly from
/// [`AcrylicConfig::kanso_default`], avoiding duplicated fallback token strings in UI crates.
pub fn render_default_tokens_css(mode: ThemeMode) -> String {
    let cfg = AcrylicConfig::kanso_default(mode);
    let bg_alpha = cfg.surface_opacity.clamp(0.00, 1.00);
    let inner_alpha = cfg.inner_surface_opacity.clamp(0.00, 1.00);
    let (bar_alpha, popover_alpha) = derived_token_alphas(bg_alpha);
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
    render_tokens_css_with_chrome(
        mode,
        bg_alpha,
        inner_alpha,
        bar_alpha,
        popover_alpha,
        cfg.active_accent(),
        outline,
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
    let bg_a = bg_alpha.clamp(0.0, 1.0);
    let in_a = inner_alpha.clamp(0.0, 1.0);
    let bar_a = bar_alpha.clamp(0.0, 1.0);
    let pop_a = popover_alpha.clamp(0.0, 1.0);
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
 * Managed atomically by kanso-theme-toggle and kanso-settings.\n\
 */\n\
\n\
@define-color kanso_bg           rgba(22, 22, 22, {bg_a:.2});\n\
@define-color kanso_bg_elevated  rgba(32, 32, 32, {in_a:.2});\n\
@define-color kanso_bg_popover   rgba(28, 28, 28, {pop_a:.2});\n\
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
 * Managed atomically by kanso-theme-toggle and kanso-settings.\n\
 */\n\
\n\
@define-color kanso_bg           rgba(246, 246, 246, {bg_a:.2});\n\
@define-color kanso_bg_elevated  rgba(236, 236, 236, {in_a:.2});\n\
@define-color kanso_bg_popover   rgba(250, 250, 250, {pop_a:.2});\n\
@define-color kanso_bg_bar       rgba(246, 246, 246, {bar_a:.2});\n\
@define-color kanso_border       rgba(0, 0, 0, 0.11);\n\
@define-color kanso_border_hi    rgba(255, 255, 255, 0.65);\n\
@define-color kanso_outline      rgba({or}, {og}, {ob}, {oa:.2});\n\
@define-color kanso_shell_outline rgba({sr}, {sg}, {sb}, {sa:.2});\n\
@define-color kanso_top_bevel          rgba({br}, {bg}, {bb}, {ba:.2});\n\
@define-color kanso_top_bevel_inactive rgba({bir}, {big}, {bib}, {bia:.2});\n\
@define-color kanso_hover        rgba(0, 0, 0, 0.06);\n\
@define-color kanso_active       rgba({ar}, {ag}, {ab}, 0.16);\n\
@define-color kanso_accent       {accent_hex};\n\
@define-color kanso_accent_fg    {accent_fg};\n\
@define-color kanso_fg           #181818;\n\
@define-color kanso_fg_muted     #5c5c5c;\n\
@define-color kanso_urgent       #dc2626;\n\
\n\
/* Pure neutral grayscale overrides for adw-gtk3 & GTK4 light window surfaces */\n\
@define-color window_bg_color              #f6f6f6;\n\
@define-color window_fg_color              #181818;\n\
@define-color view_bg_color                #ffffff;\n\
@define-color view_fg_color                #181818;\n\
@define-color headerbar_bg_color           #f6f6f6;\n\
@define-color headerbar_fg_color           #181818;\n\
@define-color headerbar_border_color       rgba(0, 0, 0, 0.18);\n\
@define-color headerbar_shade_color        rgba(0, 0, 0, 0.12);\n\
@define-color headerbar_darker_shade_color rgba(0, 0, 0, 0.12);\n\
@define-color sidebar_bg_color             #ececec;\n\
@define-color sidebar_fg_color             #181818;\n\
@define-color sidebar_backdrop_color       #f2f2f2;\n\
@define-color sidebar_shade_color          rgba(0, 0, 0, 0.07);\n\
@define-color sidebar_border_color         rgba(0, 0, 0, 0.07);\n\
@define-color card_bg_color                #ffffff;\n\
@define-color card_shade_color             rgba(0, 0, 0, 0.07);\n\
@define-color dialog_bg_color              #f6f6f6;\n\
@define-color popover_bg_color             #ffffff;\n\
@define-color popover_shade_color          rgba(0, 0, 0, 0.07);\n\
@define-color thumbnail_bg_color           #ffffff;\n\
@define-color shade_color                  rgba(0, 0, 0, 0.07);\n\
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
    fn focused_window_always_stays_opaque_and_defaults_have_shadow_12() {
        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert_eq!(cfg.shadow_radius, 12);
        assert!((cfg.kawase_offset - 2.00).abs() < 1e-6);
        assert_eq!(cfg.kawase_iterations, 3);
        assert_eq!(cfg.kawase_degrade, 3);
        assert!((cfg.noise_strength - 0.020).abs() < 1e-6);
        assert!((cfg.surface_opacity - 0.50).abs() < 1e-6);
        assert!((cfg.inner_surface_opacity - 0.35).abs() < 1e-6);
        assert!(
            (AcrylicConfig::kanso_default(ThemeMode::Light).inner_surface_opacity - 0.35).abs()
                < 1e-6
        );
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
        cfg.inner_surface_opacity = 0.50;
        cfg.apply_preset(AcrylicPreset::Performance);
        assert_eq!(cfg.detect_preset(), Some(AcrylicPreset::Performance));
        assert!((cfg.window_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.surface_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.inner_surface_opacity - 1.0).abs() < 1e-6);
        assert!((cfg.translucent_app_alpha - 1.0).abs() < 1e-6);
        assert_eq!(cfg.kawase_iterations, 0);
        assert!((cfg.noise_strength - 0.0).abs() < 1e-6);
        assert!((cfg.tint_alpha - 0.0).abs() < 1e-6);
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
        cfg.window_opacity = 0.82;
        cfg.inner_surface_opacity = 0.45;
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
            Some("0.0")
        );

        let reloaded = load_acrylic_config(&paths);
        assert_eq!(reloaded.corner_radius, 14);
        assert_eq!(reloaded.shadow_radius, 6);
        assert!((reloaded.window_opacity - 0.82).abs() < 1e-4);
        assert!((reloaded.inner_surface_opacity - 0.45).abs() < 1e-4);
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
        let expected_dark_premul = (22.0 / 255.0) * cfg.surface_opacity;
        assert!((fg_applied.r - expected_dark_premul).abs() < 1e-3);
        assert!((fg_applied.a - cfg.surface_opacity).abs() < 1e-3);
        let css_applied = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        assert!(css_applied.contains("rgba(22, 22, 22,"));
        assert!(
            css_applied.contains("@define-color accent_bg_color                   @kanso_accent;")
        );

        // Light mode also premultiplies rgba(246, 246, 246, surface_opacity) for pixdecor
        let mut light_cfg = cfg.clone();
        light_cfg.mode = ThemeMode::Light;
        light_cfg.surface_opacity = 0.50;
        apply_acrylic_config(&paths, &light_cfg, false).unwrap();
        let wf_light = fs::read_to_string(paths.wayfire_ini()).unwrap();
        let fg_light =
            RgbaColor::from_wayfire_str(&get_key(&wf_light, "pixdecor", "fg_color").unwrap())
                .unwrap();
        let bg_light =
            RgbaColor::from_wayfire_str(&get_key(&wf_light, "pixdecor", "bg_color").unwrap())
                .unwrap();
        assert_eq!(fg_light, bg_light);
        assert!((fg_light.r - (246.0 / 255.0) * 0.50).abs() < 1e-3);
        assert!((fg_light.a - 0.50).abs() < 1e-3);

        // Applying Performance removes all transparency across CSS tokens, pixdecor, foot, and unfocused window opacity
        cfg.apply_preset(AcrylicPreset::Performance);
        cfg.corner_radius = 0;
        cfg.shadow_radius = 0;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let wf_perf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        // Top bevel keeps overlay_engine enabled even when corners/shadow/outline are 0.
        assert_eq!(
            get_key(&wf_perf, "pixdecor", "overlay_engine").as_deref(),
            Some("rounded_corners")
        );
        assert_eq!(
            get_key(&wf_perf, "pixdecor", "outline_width").as_deref(),
            Some("0.0")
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
                "#4499FF",
                "#141414",
            ),
            (AccentPreset::Ice, "Ice", "#0891B2", "#65CCC4", "#141414"),
            (AccentPreset::Sage, "Sage", "#0D9488", "#94EA99", "#141414"),
            (AccentPreset::Iris, "Iris", "#6D28D9", "#E79AD4", "#141414"),
            (AccentPreset::Rose, "Rose", "#E11D48", "#ED1F4D", "#ffffff"),
            (
                AccentPreset::Amber,
                "Amber",
                "#D97706",
                "#F3D791",
                "#141414",
            ),
            (
                AccentPreset::Copper,
                "Copper",
                "#C2410C",
                "#BE8660",
                "#ffffff",
            ),
            (
                AccentPreset::Graphite,
                "Graphite",
                "#3F3F46",
                "#E4E4E7",
                "#141414",
            ),
        ];
        assert_eq!(AccentPreset::ALL.len(), expected.len());
        for (preset, name, light_hex, dark_hex, dark_fg) in expected {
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
            assert_eq!(preset.light_color().contrasting_fg_hex(), "#ffffff");
            assert_eq!(preset.dark_color().contrasting_fg_hex(), dark_fg);
        }

        // Default is Iris adaptive pair
        let dark_def = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert_eq!(dark_def.active_accent().to_hex_upper(), "#E79AD4");
        assert_eq!(dark_def.accent_light.to_hex_upper(), "#6D28D9");
        assert_eq!(dark_def.active_accent_preset(), Some(AccentPreset::Iris));
        assert!(!dark_def.accent_same_for_both);

        let light_def = AcrylicConfig::kanso_default(ThemeMode::Light);
        assert_eq!(light_def.active_accent().to_hex_upper(), "#6D28D9");
        assert_eq!(light_def.accent_dark.to_hex_upper(), "#E79AD4");
        assert_eq!(light_def.active_accent_preset(), Some(AccentPreset::Iris));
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
        cfg.surface_opacity = 0.70;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let dark_kv = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(true)
                .join("KansoAcrylicDark.kvconfig"),
        )
        .unwrap();
        assert!(dark_kv.contains("translucent_windows=true\n"));
        assert!(dark_kv.contains("reduce_window_opacity=30\n"));
        assert!(dark_kv.contains("reduce_menu_opacity=30\n"));
        assert!(dark_kv.contains("[Menu]\nframe.top=10\n"));
        assert!(paths
            .kvantum_user_theme_dir(true)
            .join("KansoAcrylicDark.svg")
            .exists());

        cfg.apply_preset(AcrylicPreset::Performance);
        apply_acrylic_config(&paths, &cfg, false).unwrap();
        let opaque_kv = fs::read_to_string(
            paths
                .kvantum_user_theme_dir(false)
                .join("KansoAcrylicLight.kvconfig"),
        )
        .unwrap();
        assert!(opaque_kv.contains("translucent_windows=false\n"));
        assert!(opaque_kv.contains("reduce_window_opacity=0\n"));
        assert!(opaque_kv.contains("reduce_menu_opacity=0\n"));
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
            Some("0.0")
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
        assert!(dark_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.00);"));
        assert!(dark_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);"));
        assert!(dark_tokens
            .contains("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.07);"));

        let light_cfg = AcrylicConfig::kanso_default(ThemeMode::Light);
        apply_acrylic_config(&paths, &light_cfg, false).unwrap();
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(
            light_tokens.contains("@define-color kanso_bg_popover   rgba(250, 250, 250, 0.50);")
        );
        assert!(light_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.00);"));
        let wf_light = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&wf_light, "pixdecor", "outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.180")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_outline_color").as_deref(),
            Some("0.000 0.000 0.000 0.100")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.150")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_top_bevel_color").as_deref(),
            Some("1.000 1.000 1.000 0.081")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.340")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "inactive_shadow_color").as_deref(),
            Some("0.000 0.000 0.000 0.200")
        );
        assert_eq!(
            get_key(&wf_light, "pixdecor", "shadow_vertical_bias").as_deref(),
            Some("1.0")
        );
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);"));
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.08);"));
    }

    #[test]
    fn render_default_tokens_css_matches_kanso_default() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let cfg = AcrylicConfig::kanso_default(mode);
            let css = render_default_tokens_css(mode);
            assert!(
                (read_token_alpha(&css, "kanso_bg").unwrap() - cfg.surface_opacity).abs() < 1e-4
            );
            assert!(
                (read_token_alpha(&css, "kanso_bg_bar").unwrap() - cfg.surface_opacity).abs()
                    < 1e-4
            );
            assert!(
                (read_token_alpha(&css, "kanso_bg_popover").unwrap() - cfg.surface_opacity).abs()
                    < 1e-4
            );
            let expected_bar = match mode {
                ThemeMode::Dark => "@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);",
                ThemeMode::Light => "@define-color kanso_bg_bar       rgba(246, 246, 246, 0.50);",
            };
            assert!(css.contains(expected_bar));
            assert!(
                (read_token_alpha(&css, "kanso_bg_elevated").unwrap() - cfg.inner_surface_opacity)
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
        assert!((dark.kawase_offset - 2.00).abs() < 1e-6);
        assert_eq!(dark.kawase_iterations, 3);
        assert_eq!(dark.kawase_degrade, 3);
        assert_eq!(dark.tint_color.to_wayfire_str(), "0.000 0.000 0.000 1.000");
        assert!((dark.tint_alpha - 0.00).abs() < 1e-6);
        assert!((dark.noise_strength - 0.020).abs() < 1e-6);
        assert_eq!(dark.active_accent_preset(), Some(AccentPreset::Iris));
        assert_eq!(dark.detect_preset(), Some(AcrylicPreset::Standard));

        let light = AcrylicConfig::kanso_default(ThemeMode::Light);
        assert!((light.kawase_offset - 2.00).abs() < 1e-6);
        assert_eq!(light.kawase_iterations, 3);
        assert_eq!(light.kawase_degrade, 3);
        assert_eq!(light.tint_color.to_wayfire_str(), "0.957 0.965 0.980 1.000");
        assert!((light.tint_alpha - 0.00).abs() < 1e-6);
        assert!((light.noise_strength - 0.020).abs() < 1e-6);
        assert_eq!(light.active_accent_preset(), Some(AccentPreset::Iris));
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
        cfg.surface_opacity = 0.0;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let reloaded = load_acrylic_config(&paths);
        assert!((reloaded.surface_opacity - 0.0).abs() < 1e-6);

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

        // 1. Customize Dark outline & bevel color + opacity (outline starts disabled by default)
        let mut cfg = load_acrylic_config(&paths);
        assert!(!cfg.outline_enabled);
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
        assert!(light_css.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.18);"));
        assert!(
            light_css.contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);")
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
        assert!((synced_light.bevel_light.a - 0.15).abs() < 1e-3);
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
        cfg.kawase_offset = 3.5;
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

        // Customize Dark mode: custom tint, bevel OFF, outline OFF, custom blur
        let mut cfg = load_acrylic_config(&paths);
        cfg.set_active_tint_color(RgbaColor::from_hex_str("#1a2b3c").unwrap());
        cfg.set_active_tint_alpha(0.35);
        cfg.bevel_enabled = false;
        cfg.outline_enabled = false;
        cfg.noise_strength = 0.033;
        cfg.surface_opacity = 0.70;
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        // Switch Dark -> Light
        switch_theme_mode(&paths, ThemeMode::Light, false).unwrap();
        let light_cfg = load_acrylic_config(&paths);
        assert_eq!(light_cfg.mode, ThemeMode::Light);
        assert!(!light_cfg.bevel_enabled);
        assert!(!light_cfg.outline_enabled);
        assert_eq!(light_cfg.tint_color.to_hex(), "#f4f6fa");
        assert!((light_cfg.tint_alpha - 0.00).abs() < 0.01);
        let light_wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert_eq!(
            get_key(&light_wf, "pixdecor", "top_bevel_width").as_deref(),
            Some("0.0")
        );
        assert_eq!(
            get_key(&light_wf, "pixdecor", "outline_width").as_deref(),
            Some("0.0")
        );
        // Scale bg_color alpha scales gently with surface_opacity (0.70 -> 0.89 + 0.08*0.70 = 0.946)
        assert_eq!(
            get_key(&light_wf, "scale", "bg_color").as_deref(),
            Some("0.965 0.965 0.965 0.946")
        );
        // Scale border_color remains a visible structural hairline even with Window Outline OFF
        assert_eq!(
            get_key(&light_wf, "scale", "border_color").as_deref(),
            Some("0.000 0.000 0.000 0.160")
        );
        let light_tokens = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(light_tokens
            .contains("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.00);"));
        assert!(light_tokens.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.00);"));

        // Customize Light tint too, then switch Light -> Dark
        let mut light_edit = load_acrylic_config(&paths);
        light_edit.set_active_tint_color(RgbaColor::from_hex_str("#ddeeff").unwrap());
        light_edit.set_active_tint_alpha(0.22);
        apply_acrylic_config(&paths, &light_edit, false).unwrap();

        switch_theme_mode(&paths, ThemeMode::Dark, false).unwrap();
        let dark_again = load_acrylic_config(&paths);
        assert_eq!(dark_again.mode, ThemeMode::Dark);
        assert!(!dark_again.bevel_enabled);
        assert!(!dark_again.outline_enabled);
        assert_eq!(dark_again.tint_color.to_hex(), "#1a2b3c");
        assert!((dark_again.tint_alpha - 0.35).abs() < 0.01);
        assert_eq!(dark_again.tint_light.to_hex(), "#ddeeff");
        assert!((dark_again.tint_light.a - 0.22).abs() < 0.01);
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
        cfg.kawase_iterations = 4;
        cfg.noise_strength = 0.031;
        cfg.contrast = 1.12;
        cfg.vibrancy = 0.45;
        cfg.apply_accent_preset(AccentPreset::Cobalt);

        let (updated, swapped) = sync_hyprlock_conf(hypr, &cfg, &paths, true);
        assert!(!swapped, "custom wallpaper must never be overwritten");
        assert!(updated.contains("path = /home/custom/my-wall.png"));
        assert!(updated.contains("blur_passes = 4"));
        assert!(updated.contains("noise = 0.031"));
        assert!(updated.contains("contrast = 1.12"));
        assert!(updated.contains("vibrancy = 0.45"));
        assert!(updated.contains("inner_color = rgba(246, 246, 246, 0.78)"));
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
        let geo_css = fs::read_to_string(paths.geometry_css()).unwrap();
        assert!(geo_css.contains("border-radius: 0px;"));
        assert!(geo_css.contains("border-radius: 0px 0px 0px 0px;"));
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

        // 1. Default values emit mode-appropriate @kanso_shell_outline even when window outline is off.
        let mut cfg = AcrylicConfig::kanso_default(ThemeMode::Dark);
        assert!(cfg.shell_outline_enabled);
        assert!(!cfg.shell_outline_follow_window);
        assert!(!cfg.outline_enabled);
        apply_acrylic_config(&paths, &cfg, false).unwrap();

        let dark_css = fs::read_to_string(paths.tokens_dark_css()).unwrap();
        let light_css = fs::read_to_string(paths.tokens_light_css()).unwrap();
        assert!(dark_css.contains("@define-color kanso_shell_outline rgba(255, 255, 255, 0.11);"));
        assert!(light_css.contains("@define-color kanso_shell_outline rgba(0, 0, 0, 0.11);"));
        assert!(dark_css.contains("@define-color kanso_outline      rgba(0, 0, 0, 0.00);"));

        // 2. Custom independent Shell Outline persists across reload and disabling sets alpha to 0.00.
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
}
