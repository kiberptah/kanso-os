use crate::acrylic::{read_theme_mode, RgbaColor, ThemeMode};
use crate::fs_util::{write_atomic_bytes, write_or_plan};
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::f64::consts::PI;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_CUSTOM_WALLPAPERS: usize = 12;
pub const GRADIENT_WIDTH: u32 = 1920;
pub const GRADIENT_HEIGHT: u32 = 1080;
pub const DEFAULT_GRADIENT_SEED_DARK: u64 = 0x4b41_4e53_4f44_4152;
pub const DEFAULT_GRADIENT_SEED_LIGHT: u64 = 0x4b41_4e53_4f4c_4947;

static SEED_COUNTER: AtomicU64 = AtomicU64::new(1);

/// How a wallpaper image is scaled to fit the desktop output (`awww img --resize`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperFit {
    /// Fill the entire display, cropping overflow while preserving aspect ratio (`awww --resize crop`).
    #[default]
    Crop,
    /// Fit the entire image inside the display with theme-matched backdrop padding (`awww --resize fit`).
    Fit,
    /// Display at original pixel size centered on the display (`awww --resize no`).
    No,
    /// Stretch to fill the display without preserving aspect ratio (`awww --resize stretch`).
    Stretch,
}

impl WallpaperFit {
    pub const ALL: [Self; 4] = [Self::Crop, Self::Fit, Self::No, Self::Stretch];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Crop => "Fill",
            Self::Fit => "Fit",
            Self::No => "Center",
            Self::Stretch => "Stretch",
        }
    }

    pub const fn awww_arg(self) -> &'static str {
        match self {
            Self::Crop => "crop",
            Self::Fit => "fit",
            Self::No => "no",
            Self::Stretch => "stretch",
        }
    }

    pub const fn ini_value(self) -> &'static str {
        self.awww_arg()
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "crop" | "fill" | "cover" => Some(Self::Crop),
            "fit" | "contain" => Some(Self::Fit),
            "no" | "center" | "centered" | "none" => Some(Self::No),
            "stretch" => Some(Self::Stretch),
            _ => None,
        }
    }
}

pub fn fill_color_hex_for_mode(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "161616ff",
        ThemeMode::Light => "f6f6f6ff",
    }
}

pub fn read_wallpaper_fit(paths: &KansoPaths) -> WallpaperFit {
    fs::read_to_string(paths.appearance_ini())
        .ok()
        .and_then(|ini| get_key(&ini, "wallpaper", "fit"))
        .and_then(|v| WallpaperFit::parse(&v))
        .unwrap_or_default()
}

pub fn write_wallpaper_fit(
    paths: &KansoPaths,
    fit: WallpaperFit,
    dry_run: bool,
) -> io::Result<String> {
    let app_ini_path = paths.appearance_ini();
    let existing = fs::read_to_string(&app_ini_path).unwrap_or_default();
    let updates = BTreeMap::from([(
        "wallpaper".to_string(),
        BTreeMap::from([("fit".to_string(), fit.ini_value().to_string())]),
    )]);
    let next = update_sections(&existing, &updates, true);
    write_or_plan(&app_ini_path, &next, dry_run)
}

pub fn is_supported_wallpaper_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "qoi"
    )
}

pub fn is_supported_wallpaper_file(path: &Path) -> bool {
    path.is_file() && is_supported_wallpaper_ext(path)
}

pub fn is_builtin_wallpaper(paths: &KansoPaths, path: &Path) -> bool {
    if path == paths.default_wallpaper(true) || path == paths.default_wallpaper(false) {
        return true;
    }
    path.parent() == Some(paths.system_wallpapers_dir().as_path())
}

pub fn is_gradient_wallpaper(paths: &KansoPaths, path: &Path) -> bool {
    if path == paths.gradient_wallpaper(true) || path == paths.gradient_wallpaper(false) {
        return true;
    }
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("wallpaper-gradient-dark.png" | "wallpaper-gradient-light.png")
    ) && path.parent() == Some(paths.kanso_dir().as_path())
}

pub fn is_managed_wallpaper(paths: &KansoPaths, path: &Path) -> bool {
    is_builtin_wallpaper(paths, path) || is_gradient_wallpaper(paths, path)
}

pub fn wallpaper_display_name(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("kanso-dark.png") => "Kanso Dark".to_string(),
        Some("kanso-light.png") => "Kanso Light".to_string(),
        Some("wallpaper-gradient-dark.png" | "wallpaper-gradient-light.png") => {
            "Gradient".to_string()
        }
        Some(other) => path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(other)
            .to_string(),
        None => "Custom Wallpaper".to_string(),
    }
}

pub fn wallpaper_source_hint(paths: &KansoPaths, path: &Path) -> String {
    if is_gradient_wallpaper(paths, path) {
        return "Generated".to_string();
    }
    if is_builtin_wallpaper(paths, path) {
        return "Built-in".to_string();
    }
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "Custom".to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperEntry {
    pub path: PathBuf,
    pub label: String,
    pub builtin: bool,
}

/// Discovers any extra system wallpapers installed under `/usr/share/backgrounds/kanso/`
/// (excluding the legacy `kanso-dark.png` and `kanso-light.png` presets, which are replaced
/// in the Settings strip by the dynamic Gradient tile).
pub fn discover_builtin_wallpapers(paths: &KansoPaths) -> Vec<WallpaperEntry> {
    let dark = paths.default_wallpaper(true);
    let light = paths.default_wallpaper(false);
    let mut seen = HashSet::from([dark, light]);
    let mut entries = Vec::new();

    let dir = paths.system_wallpapers_dir();
    if let Ok(rd) = fs::read_dir(&dir) {
        let mut extras: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| is_supported_wallpaper_file(p) && !seen.contains(p))
            .collect();
        extras.sort();
        for p in extras {
            seen.insert(p.clone());
            entries.push(WallpaperEntry {
                label: wallpaper_display_name(&p),
                path: p,
                builtin: true,
            });
        }
    }

    entries
}

/// Per-theme saved state for the generated Gradient wallpaper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GradientModeState {
    pub seed: u64,
    /// Accent hex (`#rrggbb`) used when the mode's PNG on disk was last rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_accent: Option<String>,
}

/// Independent Dark and Light states for the single Gradient wallpaper tile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GradientWallpaperState {
    #[serde(default = "GradientModeState::default_dark")]
    pub dark: GradientModeState,
    #[serde(default = "GradientModeState::default_light")]
    pub light: GradientModeState,
}

impl GradientModeState {
    pub fn default_dark() -> Self {
        Self {
            seed: DEFAULT_GRADIENT_SEED_DARK,
            rendered_accent: None,
        }
    }

    pub fn default_light() -> Self {
        Self {
            seed: DEFAULT_GRADIENT_SEED_LIGHT,
            rendered_accent: None,
        }
    }
}

impl Default for GradientWallpaperState {
    fn default() -> Self {
        Self {
            dark: GradientModeState::default_dark(),
            light: GradientModeState::default_light(),
        }
    }
}

impl GradientWallpaperState {
    pub fn for_mode(&self, mode: ThemeMode) -> &GradientModeState {
        match mode {
            ThemeMode::Dark => &self.dark,
            ThemeMode::Light => &self.light,
        }
    }

    pub fn for_mode_mut(&mut self, mode: ThemeMode) -> &mut GradientModeState {
        match mode {
            ThemeMode::Dark => &mut self.dark,
            ThemeMode::Light => &mut self.light,
        }
    }

    /// Produces a fresh seed distinct from `prev` for gradient regeneration.
    pub fn next_seed(prev: u64) -> u64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let seq = SEED_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut candidate = splitmix64(
            prev.wrapping_add(0x9e37_79b9_7f4a_7c15)
                ^ nanos
                ^ seq.wrapping_mul(0xbf58_476d_1ce4_e5b9),
        );
        if candidate == prev {
            candidate = splitmix64(prev.wrapping_add(1));
        }
        candidate
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WallpaperLibraryDisk {
    #[serde(default)]
    custom: Vec<PathBuf>,
    #[serde(default)]
    gradient: GradientWallpaperState,
}

/// Persisted list of user-added/recent custom wallpapers and per-theme gradient state
/// (`~/.config/kanso/wallpapers.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WallpaperLibrary {
    pub custom: Vec<PathBuf>,
    pub gradient: GradientWallpaperState,
}

impl WallpaperLibrary {
    pub fn load(paths: &KansoPaths) -> Self {
        let raw = fs::read_to_string(paths.wallpapers_json()).ok();
        let disk = raw
            .and_then(|s| serde_json::from_str::<WallpaperLibraryDisk>(&s).ok())
            .unwrap_or_default();

        let mut seen = HashSet::new();
        let mut custom = Vec::new();
        for path in disk.custom {
            if is_managed_wallpaper(paths, &path) || !is_supported_wallpaper_file(&path) {
                continue;
            }
            if seen.insert(path.clone()) {
                custom.push(path);
                if custom.len() >= MAX_CUSTOM_WALLPAPERS {
                    break;
                }
            }
        }
        Self {
            custom,
            gradient: disk.gradient,
        }
    }

    pub fn save(&self, paths: &KansoPaths, dry_run: bool) -> io::Result<String> {
        let disk = WallpaperLibraryDisk {
            custom: self.custom.clone(),
            gradient: self.gradient.clone(),
        };
        let mut json = serde_json::to_string_pretty(&disk)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        json.push('\n');
        write_or_plan(&paths.wallpapers_json(), &json, dry_run)
    }

    /// Adds or promotes `path` to the front of custom wallpapers if it is not a built-in
    /// or generated gradient backdrop. Returns `true` if the list changed.
    pub fn remember(&mut self, paths: &KansoPaths, path: &Path) -> bool {
        if is_managed_wallpaper(paths, path) {
            return false;
        }
        let target = path.to_path_buf();
        if self.custom.first() == Some(&target) {
            return false;
        }
        self.custom.retain(|p| p != &target);
        self.custom.insert(0, target);
        self.custom.truncate(MAX_CUSTOM_WALLPAPERS);
        true
    }

    /// Removes `path` from the saved custom wallpaper list (never touches files on disk).
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.custom.len();
        self.custom.retain(|p| p != path);
        self.custom.len() != before
    }

    /// Returns the ordered gallery entries that follow the dedicated first Gradient tile:
    /// any extra system wallpapers followed by saved custom wallpapers (ensuring an
    /// out-of-band custom `current` wallpaper is also listed).
    pub fn all_entries(&self, paths: &KansoPaths, current: &Path) -> Vec<WallpaperEntry> {
        let mut entries = discover_builtin_wallpapers(paths);
        let mut seen: HashSet<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();

        if !is_managed_wallpaper(paths, current) && !seen.contains(current) && current.is_file() {
            seen.insert(current.to_path_buf());
            entries.push(WallpaperEntry {
                label: wallpaper_display_name(current),
                path: current.to_path_buf(),
                builtin: false,
            });
        }

        for path in &self.custom {
            if !is_managed_wallpaper(paths, path) && seen.insert(path.clone()) && path.is_file() {
                entries.push(WallpaperEntry {
                    label: wallpaper_display_name(path),
                    path: path.clone(),
                    builtin: false,
                });
            }
        }

        entries
    }
}

// ── Procedural Gradient + Noise Wallpaper Generator ─────────────────────────

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

struct Rng64(u64);

impl Rng64 {
    fn new(seed: u64) -> Self {
        Self(splitmix64(seed))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        splitmix64(self.0)
    }

    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
}

#[derive(Clone, Copy)]
struct MeshLobe {
    cx: f64,
    cy: f64,
    inv_rx: f64,
    inv_ry: f64,
    cos_t: f64,
    sin_t: f64,
    color: [f64; 3],
    strength: f64,
}

#[inline]
fn mix3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn rgb_arr(c: RgbaColor) -> [f64; 3] {
    [
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
    ]
}

/// Deterministically renders an organic mesh gradient wallpaper with 1:1 triangular
/// film grain noise in RGB (`width * height * 3` bytes) for `mode`, `accent`, and `seed`.
pub fn render_gradient_rgb(
    mode: ThemeMode,
    accent: RgbaColor,
    seed: u64,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mode_salt = match mode {
        ThemeMode::Dark => 0xd1b5_4a32_d192_ed03u64,
        ThemeMode::Light => 0x94d0_49bb_1331_11ebu64,
    };
    let mut rng = Rng64::new(seed ^ mode_salt);

    let hsv = accent.to_hsv();
    let chromatic = hsv.s >= 0.08;
    let shift_dir = if rng.next_u64() & 1 == 0 { 1.0 } else { -1.0 };

    let (base_a, base_b, lobe_colors, lobe_strengths, noise_amp) = match mode {
        ThemeMode::Dark => {
            if chromatic {
                let primary = rgb_arr(RgbaColor::from_hsv(
                    hsv.h,
                    (hsv.s * 0.94).clamp(0.42, 0.90),
                    rng.range(0.50, 0.70),
                ));
                let secondary = rgb_arr(RgbaColor::from_hsv(
                    hsv.h + shift_dir * rng.range(24.0, 52.0),
                    (hsv.s * 0.84).clamp(0.32, 0.80),
                    rng.range(0.32, 0.50),
                ));
                let bloom = mix3(
                    rgb_arr(RgbaColor::from_hsv(
                        hsv.h - shift_dir * rng.range(10.0, 28.0),
                        (hsv.s * 0.58).clamp(0.20, 0.62),
                        rng.range(0.60, 0.78),
                    )),
                    [0.92, 0.94, 0.98],
                    0.12,
                );
                let deep = rgb_arr(RgbaColor::from_hsv(hsv.h, 0.22, rng.range(0.03, 0.055)));
                let ba = mix3([0.045, 0.048, 0.058], primary, 0.07);
                let bb = mix3([0.082, 0.088, 0.106], secondary, 0.14);
                (
                    ba,
                    bb,
                    [primary, secondary, bloom, deep],
                    [
                        rng.range(0.76, 0.92),
                        rng.range(0.60, 0.78),
                        rng.range(0.30, 0.46),
                        rng.range(0.58, 0.78),
                    ],
                    9.5 / 255.0,
                )
            } else {
                // Architectural Graphite studio dark gradient
                let tint = rng.range(-0.012, 0.018);
                let ba = [0.045, 0.048, (0.055 + tint).clamp(0.03, 0.09)];
                let bb = [0.095, 0.100, (0.114 + tint).clamp(0.07, 0.15)];
                let primary = [0.29, 0.31, (0.35 + tint).clamp(0.24, 0.42)];
                let secondary = [0.17, 0.185, (0.215 + tint).clamp(0.14, 0.28)];
                let bloom = [0.42, 0.44, (0.48 + tint).clamp(0.36, 0.56)];
                let deep = [0.03, 0.032, 0.038];
                (
                    ba,
                    bb,
                    [primary, secondary, bloom, deep],
                    [
                        rng.range(0.68, 0.84),
                        rng.range(0.56, 0.74),
                        rng.range(0.26, 0.40),
                        rng.range(0.62, 0.80),
                    ],
                    9.5 / 255.0,
                )
            }
        }
        ThemeMode::Light => {
            if chromatic {
                // Rich, sunlit, high-chroma Light mesh palette (vibrant without feeling dark).
                let vivid_primary = rgb_arr(RgbaColor::from_hsv(
                    hsv.h,
                    (hsv.s * 0.94).clamp(0.56, 0.92),
                    rng.range(0.84, 0.97),
                ));
                let vivid_secondary = rgb_arr(RgbaColor::from_hsv(
                    hsv.h + shift_dir * rng.range(30.0, 66.0),
                    (hsv.s * 0.88).clamp(0.48, 0.88),
                    rng.range(0.82, 0.96),
                ));
                let vivid_deep = rgb_arr(RgbaColor::from_hsv(
                    hsv.h - shift_dir * rng.range(16.0, 42.0),
                    (hsv.s * 0.96).clamp(0.58, 0.94),
                    rng.range(0.68, 0.85),
                ));
                let vivid_highlight = rgb_arr(RgbaColor::from_hsv(
                    hsv.h + shift_dir * rng.range(12.0, 32.0),
                    (hsv.s * 0.42).clamp(0.18, 0.45),
                    0.99,
                ));
                let primary = mix3([0.985, 0.988, 0.995], vivid_primary, rng.range(0.66, 0.82));
                let secondary = mix3(
                    [0.980, 0.984, 0.992],
                    vivid_secondary,
                    rng.range(0.58, 0.76),
                );
                let deep = mix3([0.960, 0.968, 0.985], vivid_deep, rng.range(0.66, 0.82));
                let glow = mix3(
                    [0.995, 0.992, 0.988],
                    vivid_highlight,
                    rng.range(0.32, 0.48),
                );
                let ba = mix3([0.960, 0.966, 0.982], vivid_primary, rng.range(0.22, 0.34));
                let bb = mix3(
                    [0.925, 0.935, 0.960],
                    vivid_secondary,
                    rng.range(0.30, 0.44),
                );
                (
                    ba,
                    bb,
                    [primary, secondary, deep, glow],
                    [
                        rng.range(0.82, 0.95),
                        rng.range(0.72, 0.88),
                        rng.range(0.62, 0.80),
                        rng.range(0.34, 0.50),
                    ],
                    7.5 / 255.0,
                )
            } else {
                // Sculptural sunlit silver-slate Graphite light gradient with gentle warmth/cool depth.
                let cool = rng.range(0.015, 0.042);
                let warm = rng.range(0.008, 0.024);
                let ba = [(0.92 + warm).min(0.98), 0.93, (0.95 + cool * 0.5).min(0.99)];
                let bb = [0.78, 0.81, (0.85 + cool).min(0.94)];
                let primary = [0.58, 0.63, (0.71 + cool).min(0.82)];
                let secondary = [(0.74 + warm).min(0.84), 0.73, 0.78];
                let deep = [0.46, 0.51, (0.59 + cool).min(0.70)];
                let glow = [0.97, 0.975, 0.99];
                (
                    ba,
                    bb,
                    [primary, secondary, deep, glow],
                    [
                        rng.range(0.76, 0.90),
                        rng.range(0.64, 0.80),
                        rng.range(0.56, 0.72),
                        rng.range(0.36, 0.52),
                    ],
                    7.5 / 255.0,
                )
            }
        }
    };

    // Place the 4 lobes across distinct shuffled quadrants so every click creates a
    // balanced, asymmetric, non-clumping composition.
    let mut quads: [(f64, f64); 4] = [
        (rng.range(0.06, 0.42), rng.range(0.06, 0.44)),
        (rng.range(0.58, 0.94), rng.range(0.06, 0.44)),
        (rng.range(0.06, 0.42), rng.range(0.56, 0.94)),
        (rng.range(0.58, 0.94), rng.range(0.56, 0.94)),
    ];
    for i in (1..4).rev() {
        let j = (rng.next_u64() as usize) % (i + 1);
        quads.swap(i, j);
    }

    let mut lobes = [MeshLobe {
        cx: 0.5,
        cy: 0.5,
        inv_rx: 2.0,
        inv_ry: 2.0,
        cos_t: 1.0,
        sin_t: 0.0,
        color: [0.0; 3],
        strength: 0.0,
    }; 4];
    for i in 0..4 {
        let (cx, cy) = quads[i];
        let rx = if i == 2 {
            rng.range(0.38, 0.62)
        } else if i == 3 && mode == ThemeMode::Light {
            // Keep the Light highlight lobe compact so it adds airy shimmer without bleaching color.
            rng.range(0.30, 0.48)
        } else {
            rng.range(0.46, 0.82)
        };
        let ry = rx * rng.range(0.62, 1.25);
        let theta = rng.range(0.0, PI);
        lobes[i] = MeshLobe {
            cx,
            cy,
            inv_rx: 1.0 / rx,
            inv_ry: 1.0 / ry,
            cos_t: theta.cos(),
            sin_t: theta.sin(),
            color: lobe_colors[i],
            strength: lobe_strengths[i],
        };
    }

    let base_angle = rng.range(0.0, 2.0 * PI);
    let base_dx = base_angle.cos();
    let base_dy = base_angle.sin();

    // Gentle low-frequency silk warp turns radial lobes into flowing organic folds.
    let warp_amp = rng.range(0.075, 0.145);
    let freq_x = rng.range(0.65, 1.15) * PI;
    let freq_y = rng.range(0.65, 1.15) * PI;
    let phase_1 = rng.range(0.0, 2.0 * PI);
    let phase_2 = rng.range(0.0, 2.0 * PI);
    let phase_3 = rng.range(0.0, 2.0 * PI);
    let phase_4 = rng.range(0.0, 2.0 * PI);

    let eval_smooth = |u: f64, v: f64| -> [f64; 3] {
        let wu = u + warp_amp * (v * freq_y + phase_1).sin() * (u * freq_x * 0.7 + phase_2).cos();
        let wv = v + warp_amp * (u * freq_x + phase_3).cos() * (v * freq_y * 0.7 + phase_4).sin();

        let bt = (((wu - 0.5) * base_dx + (wv - 0.5) * base_dy) * 0.85 + 0.5).clamp(0.0, 1.0);
        let smooth_bt = bt * bt * (3.0 - 2.0 * bt);
        let mut col = mix3(base_a, base_b, smooth_bt);

        for lobe in &lobes {
            let dx = wu - lobe.cx;
            let dy = wv - lobe.cy;
            let lx = (dx * lobe.cos_t + dy * lobe.sin_t) * lobe.inv_rx;
            let ly = (-dx * lobe.sin_t + dy * lobe.cos_t) * lobe.inv_ry;
            let dist2 = lx * lx + ly * ly;
            if dist2 < 9.0 {
                let falloff = (-dist2 * 1.15).exp();
                col = mix3(col, lobe.color, lobe.strength * falloff);
            }
        }
        col
    };

    // Evaluate the low-frequency gradient field on a coarse grid for large outputs
    // (1/4 resolution, bilinearly upsampled), then apply crisp 1:1 film grain per pixel.
    let stride = if w > 256 || h > 256 { 4usize } else { 1usize };
    let gw = w.div_ceil(stride) + 1;
    let gh = h.div_ceil(stride) + 1;
    let inv_wm1 = if w > 1 { 1.0 / (w - 1) as f64 } else { 0.0 };
    let inv_hm1 = if h > 1 { 1.0 / (h - 1) as f64 } else { 0.0 };

    let mut grid = vec![[0.0f64; 3]; gw * gh];
    for gy in 0..gh {
        let py = (gy * stride).min(h - 1);
        let v = py as f64 * inv_hm1;
        let row_off = gy * gw;
        for gx in 0..gw {
            let px = (gx * stride).min(w - 1);
            let u = px as f64 * inv_wm1;
            grid[row_off + gx] = eval_smooth(u, v);
        }
    }

    let mut out = vec![0u8; w * h * 3];
    let noise_seed = splitmix64(seed ^ 0xa5a5_5a5a_f00d_cafe);
    let inv_stride = 1.0 / stride as f64;
    let inv_65535 = 1.0 / 65535.0;

    for y in 0..h {
        let gy = y / stride;
        let fy = (y - gy * stride) as f64 * inv_stride;
        let gy1 = (gy + 1).min(gh - 1);
        let row0 = gy * gw;
        let row1 = gy1 * gw;
        let y_hash = splitmix64(noise_seed ^ ((y as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
        let out_row = y * w * 3;

        for x in 0..w {
            let c = if stride == 1 {
                grid[row0 + x]
            } else {
                let gx = x / stride;
                let fx = (x - gx * stride) as f64 * inv_stride;
                let gx1 = (gx + 1).min(gw - 1);
                let c00 = grid[row0 + gx];
                let c10 = grid[row0 + gx1];
                let c01 = grid[row1 + gx];
                let c11 = grid[row1 + gx1];
                let top = [
                    c00[0] + (c10[0] - c00[0]) * fx,
                    c00[1] + (c10[1] - c00[1]) * fx,
                    c00[2] + (c10[2] - c00[2]) * fx,
                ];
                let bot = [
                    c01[0] + (c11[0] - c01[0]) * fx,
                    c01[1] + (c11[1] - c01[1]) * fx,
                    c01[2] + (c11[2] - c01[2]) * fx,
                ];
                [
                    top[0] + (bot[0] - top[0]) * fy,
                    top[1] + (bot[1] - top[1]) * fy,
                    top[2] + (bot[2] - top[2]) * fy,
                ]
            };

            // Crisp 1:1 triangular film grain + tiny micro-chroma variance (eliminates 8-bit banding)
            let hval = splitmix64(y_hash ^ (x as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9));
            let u1 = (hval & 0xffff) as f64 * inv_65535;
            let u2 = ((hval >> 16) & 0xffff) as f64 * inv_65535;
            let luma_grain = (u1 + u2 - 1.0) * noise_amp;
            let chroma_r = (((hval >> 32) & 0xff) as f64 * (1.0 / 255.0) - 0.5) * noise_amp * 0.22;
            let chroma_b = (((hval >> 40) & 0xff) as f64 * (1.0 / 255.0) - 0.5) * noise_amp * 0.22;

            let idx = out_row + x * 3;
            out[idx] = ((c[0] + luma_grain + chroma_r).clamp(0.0, 1.0) * 255.0).round() as u8;
            out[idx + 1] = ((c[1] + luma_grain).clamp(0.0, 1.0) * 255.0).round() as u8;
            out[idx + 2] = ((c[2] + luma_grain + chroma_b).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    out
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encodes an 8-bit RGB pixel buffer (`width * height * 3` bytes) into a spec-compliant
/// PNG using fast uncompressed zlib stored blocks (zero external dependencies; ideal for
/// noisy wallpapers where deflate compression is slow and yields minimal size savings).
pub fn encode_png_rgb(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w * 3;
    debug_assert_eq!(rgb.len(), row_bytes * h);

    let filtered_len = h * (row_bytes + 1);
    let mut filtered = Vec::with_capacity(filtered_len);
    for y in 0..h {
        filtered.push(0u8); // PNG filter type 0 (None)
        let start = y * row_bytes;
        filtered.extend_from_slice(&rgb[start..start + row_bytes]);
    }

    // Wrap filtered scanlines in an RFC 1950 zlib stream of RFC 1951 stored blocks.
    let block_max = 65_535usize;
    let block_count = filtered.len().div_ceil(block_max).max(1);
    let mut zlib = Vec::with_capacity(2 + filtered.len() + block_count * 5 + 4);
    zlib.extend_from_slice(&[0x78, 0x01]);

    let mut s1 = 1u32;
    let mut s2 = 0u32;
    let mut offset = 0usize;
    while offset < filtered.len() {
        let len = (filtered.len() - offset).min(block_max);
        let is_last = offset + len >= filtered.len();
        zlib.push(u8::from(is_last));
        let len16 = len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        let slice = &filtered[offset..offset + len];
        zlib.extend_from_slice(slice);

        // Update Adler-32 in 5552-byte chunks to avoid overflow before modulo 65521.
        for chunk in slice.chunks(5552) {
            for &b in chunk {
                s1 += u32::from(b);
                s2 += s1;
            }
            s1 %= 65_521;
            s2 %= 65_521;
        }
        offset += len;
    }
    if filtered.is_empty() {
        zlib.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    }
    let adler = (s2 << 16) | s1;
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit depth
    ihdr[9] = 2; // RGB truecolor
    ihdr[10] = 0; // Deflate compression
    ihdr[11] = 0; // Adaptive filtering
    ihdr[12] = 0; // No interlace
    push_png_chunk(&mut png, *b"IHDR", &ihdr);
    push_png_chunk(&mut png, *b"IDAT", &zlib);
    push_png_chunk(&mut png, *b"IEND", &[]);
    png
}

/// Ensures the generated gradient PNG for `mode` exists and matches `(seed, accent)`.
/// Returns `(path, rendered)` where `rendered` is `true` if a new PNG was written (or planned).
pub fn ensure_gradient_wallpaper(
    paths: &KansoPaths,
    mode: ThemeMode,
    accent: RgbaColor,
    seed: u64,
    force: bool,
    dry_run: bool,
) -> io::Result<(PathBuf, bool)> {
    ensure_gradient_wallpaper_sized(
        paths,
        mode,
        accent,
        seed,
        GRADIENT_WIDTH,
        GRADIENT_HEIGHT,
        force,
        dry_run,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn ensure_gradient_wallpaper_sized(
    paths: &KansoPaths,
    mode: ThemeMode,
    accent: RgbaColor,
    seed: u64,
    width: u32,
    height: u32,
    force: bool,
    dry_run: bool,
) -> io::Result<(PathBuf, bool)> {
    let target = paths.gradient_wallpaper(mode == ThemeMode::Dark);
    let accent_hex = accent.to_hex();
    let mut library = WallpaperLibrary::load(paths);
    let saved = library.gradient.for_mode(mode);

    let up_to_date = !force
        && target.is_file()
        && saved.seed == seed
        && saved.rendered_accent.as_deref() == Some(accent_hex.as_str());
    if up_to_date {
        return Ok((target, false));
    }

    if dry_run {
        return Ok((target, true));
    }

    let rgb = render_gradient_rgb(mode, accent, seed, width, height);
    let png = encode_png_rgb(width, height, &rgb);
    write_atomic_bytes(&target, &png)?;

    let slot = library.gradient.for_mode_mut(mode);
    slot.seed = seed;
    slot.rendered_accent = Some(accent_hex);
    let _ = library.save(paths, false)?;
    Ok((target, true))
}

/// Generates (if needed or forced) and applies the per-theme Gradient wallpaper.
pub fn apply_gradient_wallpaper(
    paths: &KansoPaths,
    mode: ThemeMode,
    accent: RgbaColor,
    seed: u64,
    fit: WallpaperFit,
    force_render: bool,
    dry_run: bool,
) -> io::Result<(PathBuf, Vec<String>)> {
    let (target, rendered) =
        ensure_gradient_wallpaper(paths, mode, accent, seed, force_render, dry_run)?;
    let mut actions = Vec::new();
    if rendered {
        if dry_run {
            actions.push(format!(
                "[DRY-RUN] generate {} gradient wallpaper {} (seed={seed:#x}, accent={})",
                mode.as_str(),
                target.display(),
                accent.to_hex()
            ));
        } else {
            actions.push(format!(
                "[GENERATED] {} (mode={}, seed={seed:#x}, accent={})",
                target.display(),
                mode.as_str(),
                accent.to_hex()
            ));
        }
    }
    actions.extend(apply_wallpaper_with_fit(paths, &target, fit, dry_run)?);
    Ok((target, actions))
}

/// Decodes a single `file://` URI (as delivered by GTK drag-and-drop `text/uri-list`).
pub fn parse_file_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let rest = trimmed
        .strip_prefix("file://localhost")
        .or_else(|| trimmed.strip_prefix("file://"))?;
    if !rest.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(rest)?;
    Some(PathBuf::from(decoded))
}

/// Parses a `text/uri-list` drop payload into local filesystem paths.
pub fn parse_uri_list(raw: &str) -> Vec<PathBuf> {
    raw.lines().filter_map(parse_file_uri).collect()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Sets the desktop wallpaper via `awww` (non-blocking), updates `hyprlock.conf`,
/// persists `fit` in `appearance.ini`, and records custom images in `wallpapers.json`.
pub fn apply_wallpaper_with_fit(
    paths: &KansoPaths,
    wallpaper: &Path,
    fit: WallpaperFit,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    // The lock screen stores this path as a single configuration line.
    if wallpaper.to_str().is_none_or(|s| s.contains(['\n', '\r'])) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid wallpaper filename",
        ));
    }
    if !dry_run && !wallpaper.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Wallpaper image not found: {}", wallpaper.display()),
        ));
    }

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

    actions.push(write_wallpaper_fit(paths, fit, dry_run)?);

    if !is_managed_wallpaper(paths, wallpaper) {
        let mut library = WallpaperLibrary::load(paths);
        if library.remember(paths, wallpaper) {
            actions.push(library.save(paths, dry_run)?);
        }
    }

    let mode = read_theme_mode(paths);
    let fill_color = fill_color_hex_for_mode(mode);

    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec awww img {wp_str} --resize {} --fill-color {fill_color} --transition-type fade --transition-duration 0.35 --transition-fps 60",
            fit.awww_arg()
        ));
    } else if paths.is_live_home() {
        spawn_awww_img(&wp_str, fit, fill_color);
        actions.push(format!("[WALLPAPER] {wp_str} ({})", fit.awww_arg()));
    }

    Ok(actions)
}

pub fn spawn_awww_img(wp_str: &str, fit: WallpaperFit, fill_color: &str) {
    let _ = Command::new("awww")
        .args([
            "img",
            wp_str,
            "--resize",
            fit.awww_arg(),
            "--fill-color",
            fill_color,
            "--transition-type",
            "fade",
            "--transition-duration",
            "0.35",
            "--transition-fps",
            "60",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut child| {
            let _ = std::thread::Builder::new()
                .name("kanso-awww-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn wallpaper_fit_parses_aliases_and_maps_to_awww_args() {
        assert_eq!(WallpaperFit::parse("fill"), Some(WallpaperFit::Crop));
        assert_eq!(WallpaperFit::parse("crop"), Some(WallpaperFit::Crop));
        assert_eq!(WallpaperFit::parse("fit"), Some(WallpaperFit::Fit));
        assert_eq!(WallpaperFit::parse("center"), Some(WallpaperFit::No));
        assert_eq!(WallpaperFit::parse("no"), Some(WallpaperFit::No));
        assert_eq!(WallpaperFit::parse("stretch"), Some(WallpaperFit::Stretch));
        assert_eq!(WallpaperFit::parse("bogus"), None);

        for fit in WallpaperFit::ALL {
            assert_eq!(WallpaperFit::parse(fit.ini_value()), Some(fit));
            assert_eq!(WallpaperFit::parse(fit.label()), Some(fit));
        }
    }

    #[test]
    fn uri_list_decodes_percent_encoded_file_paths() {
        let payload = "# comment\r\nfile:///home/test/Pictures/My%20Wallpaper%20%231.png\r\nfile://localhost/tmp/sunset.webp\r\nhttps://example.com/nope.png\r\n";
        let paths = parse_uri_list(payload);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/test/Pictures/My Wallpaper #1.png"),
                PathBuf::from("/tmp/sunset.webp"),
            ]
        );
    }

    #[test]
    fn library_remembers_deduplicates_prunes_and_removes_custom_wallpapers() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.system_wallpapers_dir()).unwrap();
        fs::write(paths.default_wallpaper(true), b"dark").unwrap();
        fs::write(paths.default_wallpaper(false), b"light").unwrap();

        let wp1 = tmp.path().join("aurora.png");
        let wp2 = tmp.path().join("dunes.jpg");
        let missing = tmp.path().join("deleted.webp");
        fs::write(&wp1, b"png").unwrap();
        fs::write(&wp2, b"jpg").unwrap();

        let mut lib = WallpaperLibrary::load(&paths);
        assert!(lib.custom.is_empty());
        assert!(!lib.remember(&paths, &paths.default_wallpaper(true)));
        assert!(!lib.remember(&paths, &paths.gradient_wallpaper(true)));
        assert!(!lib.remember(&paths, &paths.gradient_wallpaper(false)));
        assert!(lib.remember(&paths, &wp1));
        assert!(lib.remember(&paths, &wp2));
        // Promoting wp1 moves it to the front without duplicating.
        assert!(lib.remember(&paths, &wp1));
        assert_eq!(lib.custom, vec![wp1.clone(), wp2.clone()]);
        lib.custom.push(missing.clone());
        lib.save(&paths, false).unwrap();

        // Reload prunes missing files while preserving order.
        let mut reloaded = WallpaperLibrary::load(&paths);
        assert_eq!(reloaded.custom, vec![wp1.clone(), wp2.clone()]);

        // Legacy kanso-dark/kanso-light presets are omitted from all_entries (replaced by Gradient tile).
        let entries = reloaded.all_entries(&paths, &wp1);
        assert_eq!(entries.len(), 2);
        assert!(!entries[0].builtin && entries[0].path == wp1);
        assert!(!entries[1].builtin && entries[1].path == wp2);

        assert!(reloaded.remove(&wp2));
        reloaded.save(&paths, false).unwrap();
        assert_eq!(WallpaperLibrary::load(&paths).custom, vec![wp1]);
    }

    #[test]
    fn gradient_generator_produces_valid_noisy_pngs_and_separate_mode_states() {
        let rose = RgbaColor::from_hex_str("#ed1f4d").unwrap();
        let cobalt = RgbaColor::from_hex_str("#3b82f6").unwrap();
        let graphite_dark = RgbaColor::from_hex_str("#e4e4e7").unwrap();

        let dark_rgb = render_gradient_rgb(ThemeMode::Dark, rose, 42, 160, 90);
        let dark_rgb_same = render_gradient_rgb(ThemeMode::Dark, rose, 42, 160, 90);
        let dark_rgb_other = render_gradient_rgb(ThemeMode::Dark, rose, 99, 160, 90);
        let dark_rgb_cobalt = render_gradient_rgb(ThemeMode::Dark, cobalt, 42, 160, 90);
        let light_rgb = render_gradient_rgb(ThemeMode::Light, cobalt, 42, 160, 90);
        let graphite_rgb = render_gradient_rgb(ThemeMode::Dark, graphite_dark, 42, 160, 90);

        assert_eq!(dark_rgb.len(), 160 * 90 * 3);
        assert_eq!(dark_rgb, dark_rgb_same);
        assert_ne!(dark_rgb, dark_rgb_other);
        assert_ne!(dark_rgb, dark_rgb_cobalt);
        assert_ne!(dark_rgb, light_rgb);
        assert_ne!(dark_rgb, graphite_rgb);

        let mean_luma = |buf: &[u8]| -> f64 {
            let (pixels, _) = buf.as_chunks::<3>();
            let sum: f64 = pixels
                .iter()
                .map(|px| {
                    (0.2126 * f64::from(px[0])
                        + 0.7152 * f64::from(px[1])
                        + 0.0722 * f64::from(px[2]))
                        / 255.0
                })
                .sum();
            sum / pixels.len() as f64
        };
        assert!(
            mean_luma(&dark_rgb) < 0.45,
            "dark gradient must remain dark"
        );
        assert!(
            mean_luma(&light_rgb) > 0.55,
            "light gradient must remain bright"
        );
        let mean_sat = |buf: &[u8]| -> f64 {
            let (pixels, _) = buf.as_chunks::<3>();
            let sum: f64 = pixels
                .iter()
                .map(|px| RgbaColor::from_rgb_u8(px[0], px[1], px[2]).to_hsv().s)
                .sum();
            sum / pixels.len() as f64
        };
        assert!(
            mean_sat(&light_rgb) >= 0.25,
            "chromatic light gradient must stay colorful rather than washed out (sat={:.3})",
            mean_sat(&light_rgb)
        );

        // Verify fine film grain creates pixel-to-pixel micro-variance.
        let (dark_px, _) = dark_rgb.as_chunks::<3>();
        let diffs: usize = dark_px
            .iter()
            .zip(dark_px.iter().skip(1))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diffs > (160 * 90) / 2,
            "gradient wallpaper must include visible per-pixel noise"
        );

        // Verify PNG encoding structure (signature, IHDR, IDAT, IEND).
        let png = encode_png_rgb(160, 90, &dark_rgb);
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");

        // Verify independent persisted Dark and Light gradient states on disk.
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        let (dark_path, rendered_d) = ensure_gradient_wallpaper_sized(
            &paths,
            ThemeMode::Dark,
            rose,
            111,
            64,
            36,
            false,
            false,
        )
        .unwrap();
        assert!(rendered_d && dark_path.is_file());
        // Calling again with same seed + accent skips re-rendering.
        let (_, rendered_d_again) = ensure_gradient_wallpaper_sized(
            &paths,
            ThemeMode::Dark,
            rose,
            111,
            64,
            36,
            false,
            false,
        )
        .unwrap();
        assert!(!rendered_d_again);

        let (light_path, rendered_l) = ensure_gradient_wallpaper_sized(
            &paths,
            ThemeMode::Light,
            cobalt,
            222,
            64,
            36,
            false,
            false,
        )
        .unwrap();
        assert!(rendered_l && light_path.is_file() && light_path != dark_path);

        let lib = WallpaperLibrary::load(&paths);
        assert_eq!(lib.gradient.dark.seed, 111);
        assert_eq!(
            lib.gradient.dark.rendered_accent.as_deref(),
            Some("#ed1f4d")
        );
        assert_eq!(lib.gradient.light.seed, 222);
        assert_eq!(
            lib.gradient.light.rendered_accent.as_deref(),
            Some("#3b82f6")
        );
        assert!(lib.custom.is_empty());
    }

    #[test]
    fn apply_wallpaper_with_fit_updates_hyprlock_appearance_ini_and_library() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.hyprlock_conf().parent().unwrap()).unwrap();
        fs::write(
            paths.hyprlock_conf(),
            "background {\n    path = /usr/share/backgrounds/kanso/kanso-dark.png\n}\n",
        )
        .unwrap();

        let custom = tmp.path().join("mountain.png");
        fs::write(&custom, b"png").unwrap();

        let dry = apply_wallpaper_with_fit(&paths, &custom, WallpaperFit::Fit, true).unwrap();
        assert!(dry.iter().any(|a| a.contains("--resize fit")));
        assert_eq!(read_wallpaper_fit(&paths), WallpaperFit::Crop);

        apply_wallpaper_with_fit(&paths, &custom, WallpaperFit::Fit, false).unwrap();
        assert_eq!(read_wallpaper_fit(&paths), WallpaperFit::Fit);
        let hypr = fs::read_to_string(paths.hyprlock_conf()).unwrap();
        assert!(hypr.contains(&format!("path = {}", custom.display())));
        assert_eq!(WallpaperLibrary::load(&paths).custom, vec![custom]);

        let multiline = tmp.path().join("a\npath = b.png");
        fs::write(&multiline, b"png").unwrap();
        assert!(apply_wallpaper_with_fit(&paths, &multiline, WallpaperFit::Crop, false).is_err());
        assert_eq!(fs::read_to_string(paths.hyprlock_conf()).unwrap(), hypr);
        assert_eq!(read_wallpaper_fit(&paths), WallpaperFit::Fit);
    }

    #[test]
    fn display_name_and_source_hint_stay_clean() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        assert_eq!(
            wallpaper_display_name(&paths.default_wallpaper(true)),
            "Kanso Dark"
        );
        assert_eq!(
            wallpaper_source_hint(&paths, &paths.default_wallpaper(true)),
            "Built-in"
        );
        let custom = PathBuf::from("/home/test/Downloads/acrylic-bg-aurora-dark-1920x1080.png");
        assert_eq!(
            wallpaper_display_name(&custom),
            "acrylic-bg-aurora-dark-1920x1080"
        );
        assert_eq!(wallpaper_source_hint(&paths, &custom), "Downloads");
    }
}
