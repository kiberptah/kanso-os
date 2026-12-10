use crate::fs_util::write_or_plan;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub const CURATED_UI_FONTS: &[&str] = &[
    "Google Sans",
    "Plus Jakarta Sans",
    "Geist",
    "Outfit",
    "Inter",
    "Ubuntu",
    "Carlito",
    "DejaVu Sans",
    "IBM Plex Sans",
    "Noto Sans",
];

pub const CURATED_MONO_FONTS: &[&str] = &[
    "JetBrainsMono Nerd Font",
    "CaskaydiaCove Nerd Font",
    "IBM Plex Mono",
];

/// Regional / script suffixes that represent language-specific companions of a base family.
const SCRIPT_REGION_SUFFIXES: &[&str] = &[
    "Arabic",
    "Armenian",
    "Bengali",
    "Burmese",
    "Cherokee",
    "CJK",
    "CJK HK",
    "CJK JP",
    "CJK KR",
    "CJK SC",
    "CJK TC",
    "Cyrillic",
    "Devanagari",
    "Ethiopic",
    "Georgian",
    "Greek",
    "Gujarati",
    "Gurmukhi",
    "Hebrew",
    "HK",
    "JP",
    "Kannada",
    "Khmer",
    "KR",
    "Lao",
    "Latin",
    "Malayalam",
    "Myanmar",
    "Oriya",
    "SC",
    "Sinhala",
    "Tamil",
    "TC",
    "Telugu",
    "Thai",
    "Thai Looped",
    "Tibetan",
    "Urdu",
    "Vietnamese",
];

/// Optical / axis / packaging sub-variants that clutter pickers when the base family exists.
const SUBVARIANT_SUFFIXES: &[&str] = &[
    "Display",
    "Variable",
    "Condensed",
    "SemiCondensed",
    "ExtraCondensed",
    "Narrow",
    "Extended",
    "UI",
    "Looped",
    "Propo",
    "Mono",
];

/// Curated font rendering / hinting presets exposed in `kanso-settings` → Fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FontRenderingPreset {
    /// Linux slight vertical auto-hinting with default LCD filter.
    Smooth,
    /// Kanso OS default — Windows DirectWrite-inspired density: slight vertical hinting + light LCD
    /// filter paired with tuned FreeType stem darkening for consistent 9–11 pt visual weight.
    #[default]
    WindowsDense,
    /// Native FreeType TrueType v40 ClearType-style full bytecode hinting + light LCD filter.
    CrispV40,
    /// Unhinted glyph geometry preserving natural proportions (ideal for HiDPI / 4K / macOS feel).
    Soft,
    /// Classic TrueType v35 full pixel-grid hinting for maximum sharpness on low-DPI monitors.
    ClassicV35,
}

impl FontRenderingPreset {
    pub const ALL: &'static [Self] = &[
        Self::Smooth,
        Self::WindowsDense,
        Self::CrispV40,
        Self::Soft,
        Self::ClassicV35,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Smooth => "smooth",
            Self::WindowsDense => "windows",
            Self::CrispV40 => "crisp",
            Self::Soft => "soft",
            Self::ClassicV35 => "classic",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth (Linux)",
            Self::WindowsDense => "Balanced Dense (Windows, Default)",
            Self::CrispV40 => "Crisp (ClearType v40)",
            Self::Soft => "Soft (macOS / HiDPI)",
            Self::ClassicV35 => "Classic Sharp (GDI v35)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Smooth => {
                "Slight vertical hinting with default LCD filtering. Balanced Linux default."
            }
            Self::WindowsDense => {
                "Windows DirectWrite-inspired density with light LCD filtering and stem darkening for crisp 9–11 pt text."
            }
            Self::CrispV40 => {
                "Full TrueType v40 ClearType bytecode hinting with light LCD filtering for sharp horizontal stems."
            }
            Self::Soft => {
                "Unhinted glyph geometry preserving natural proportions. Ideal for 4K, HiDPI, and fractional scaling."
            }
            Self::ClassicV35 => {
                "Classic TrueType v35 full pixel-grid hinting for maximum sharpness on low-DPI monitors."
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "smooth" | "default" | "linux" => Some(Self::Smooth),
            "windows" | "windows-dense" | "balanced-dense" | "dense" | "directwrite" => {
                Some(Self::WindowsDense)
            }
            "crisp" | "crisp-v40" | "cleartype" | "cleartype-v40" | "v40" => Some(Self::CrispV40),
            "soft" | "unhinted" | "macos" | "hidpi" | "retina" => Some(Self::Soft),
            "classic" | "classic-v35" | "gdi" | "gdi-v35" | "v35" => Some(Self::ClassicV35),
            _ => None,
        }
    }

    /// Recommended stem weight when switching to this preset.
    pub fn default_stem_weight(self) -> StemWeight {
        match self {
            Self::WindowsDense => StemWeight::Balanced,
            Self::Smooth | Self::CrispV40 | Self::Soft | Self::ClassicV35 => StemWeight::Default,
        }
    }

    /// True when the preset uses FreeType's native TrueType bytecode interpreter (`v40`/`v35`),
    /// which ignores FreeType's `autofitter` stem darkening on `.ttf` fonts.
    pub fn uses_bytecode_interpreter(self) -> bool {
        matches!(self, Self::CrispV40 | Self::ClassicV35)
    }

    pub fn hinting_enabled(self) -> bool {
        !matches!(self, Self::Soft)
    }

    pub fn hintstyle_fc(self) -> &'static str {
        match self {
            Self::Smooth | Self::WindowsDense => "hintslight",
            Self::CrispV40 | Self::ClassicV35 => "hintfull",
            Self::Soft => "hintnone",
        }
    }

    pub fn hinting_gsettings(self) -> &'static str {
        match self {
            Self::Smooth | Self::WindowsDense => "slight",
            Self::CrispV40 | Self::ClassicV35 => "full",
            Self::Soft => "none",
        }
    }

    pub fn lcdfilter_fc(self) -> &'static str {
        match self {
            Self::Smooth | Self::Soft => "lcddefault",
            Self::WindowsDense | Self::CrispV40 | Self::ClassicV35 => "lcdlight",
        }
    }

    pub fn tt_interpreter_version(self) -> u8 {
        match self {
            Self::ClassicV35 => 35,
            Self::Smooth | Self::WindowsDense | Self::CrispV40 | Self::Soft => 40,
        }
    }
}

/// Panel-dependent subpixel antialiasing mode (orthogonal to rendering preset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubpixelMode {
    /// Standard RGB subpixel layout (100% scale LCD monitors).
    #[default]
    Rgb,
    /// Grayscale antialiasing (OLED, Wayland fractional scaling, HiDPI, or rotated displays).
    Grayscale,
    /// Inverted BGR subpixel layout.
    Bgr,
}

impl SubpixelMode {
    pub const ALL: &'static [Self] = &[Self::Rgb, Self::Grayscale, Self::Bgr];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rgb => "rgb",
            Self::Grayscale => "grayscale",
            Self::Bgr => "bgr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB (Standard LCD)",
            Self::Grayscale => "Grayscale (OLED / HiDPI)",
            Self::Bgr => "BGR (Inverted LCD)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rgb" => Some(Self::Rgb),
            "grayscale" | "greyscale" | "none" | "off" => Some(Self::Grayscale),
            "bgr" => Some(Self::Bgr),
            _ => None,
        }
    }

    pub fn fc_rgba(self) -> &'static str {
        match self {
            Self::Rgb => "rgb",
            Self::Grayscale => "none",
            Self::Bgr => "bgr",
        }
    }

    pub fn gtk_xft_rgba(self) -> &'static str {
        self.fc_rgba()
    }

    pub fn gsettings_antialiasing(self) -> &'static str {
        match self {
            Self::Rgb | Self::Bgr => "rgba",
            Self::Grayscale => "grayscale",
        }
    }

    pub fn gsettings_rgba_order(self) -> &'static str {
        match self {
            Self::Bgr => "bgr",
            Self::Rgb | Self::Grayscale => "rgb",
        }
    }
}

/// Small-size (7–12 pt) stem darkening intensity via upstream FreeType `FREETYPE_PROPERTIES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StemWeight {
    /// Upstream FreeType default (stem darkening disabled on autofitter).
    Default,
    /// Kanso OS default — dialed-back DirectWrite-like curve (`500,320,1000,220,1500,120,2000,0`) tuned for sRGB/dark UI.
    #[default]
    Balanced,
    /// Upstream FreeType standard stem-darkening curve (`500,400,1000,275,1667,275,2333,0`).
    Strong,
}

impl StemWeight {
    pub const ALL: &'static [Self] = &[Self::Default, Self::Balanced, Self::Strong];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Balanced => "balanced",
            Self::Strong => "strong",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Off",
            Self::Balanced => "Balanced (DirectWrite, Default)",
            Self::Strong => "Standard Dense (Dark Mode)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" | "off" | "none" => Some(Self::Default),
            "balanced" | "medium" | "directwrite" => Some(Self::Balanced),
            "strong" | "dense" | "standard" | "high" => Some(Self::Strong),
            _ => None,
        }
    }

    pub fn darkening_parameters(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Balanced => Some("500,320,1000,220,1500,120,2000,0"),
            Self::Strong => Some("500,400,1000,275,1667,275,2333,0"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontConfig {
    pub ui_family: String,
    pub ui_size: f64,
    pub mono_family: String,
    pub mono_size: f64,
    #[serde(default)]
    pub rendering_preset: FontRenderingPreset,
    #[serde(default)]
    pub subpixel_mode: SubpixelMode,
    #[serde(default)]
    pub stem_weight: StemWeight,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            ui_family: "Google Sans".to_string(),
            ui_size: 10.0,
            mono_family: "JetBrainsMono Nerd Font".to_string(),
            mono_size: 10.5,
            rendering_preset: FontRenderingPreset::default(),
            subpixel_mode: SubpixelMode::default(),
            stem_weight: StemWeight::default(),
        }
    }
}

impl FontConfig {
    /// Computes the upstream `FREETYPE_PROPERTIES` environment string for this rendering config.
    pub fn freetype_properties(&self) -> String {
        let mut parts = vec![format!(
            "truetype:interpreter-version={}",
            self.rendering_preset.tt_interpreter_version()
        )];

        if !self.rendering_preset.uses_bytecode_interpreter() {
            if let Some(params) = self.stem_weight.darkening_parameters() {
                for module in ["autofitter", "cff", "type1"] {
                    parts.push(format!("{module}:no-stem-darkening=0"));
                    parts.push(format!("{module}:darkening-parameters={params}"));
                }
            }
        }

        parts.join(" ")
    }
}

/// Discovers clean base UI and monospace font families in a single `fc-list` invocation,
/// removing per-language/script duplicates (e.g. hundreds of `Noto Sans <Script>` and
/// `IBM Plex Sans <Script>` entries) so one chosen base family applies across all languages
/// automatically via Fontconfig.
pub fn discover_fonts() -> (Vec<String>, Vec<String>) {
    let (all_raw, mono_raw) = query_fc_list_with_spacing();
    let ui = filter_base_font_families(&all_raw, &mono_raw, CURATED_UI_FONTS, false);
    let mono = filter_base_font_families(&mono_raw, &mono_raw, CURATED_MONO_FONTS, true);
    (ui, mono)
}

/// Discovers clean base UI font families via `fc-list`.
pub fn discover_ui_fonts() -> Vec<String> {
    discover_fonts().0
}

/// Discovers clean base monospace font families via `fc-list`, placing curated Kanso fonts first.
pub fn discover_mono_fonts() -> Vec<String> {
    let raw = query_fc_list(&[":spacing=100", "--format=%{family}\n"]);
    filter_base_font_families(&raw, &raw, CURATED_MONO_FONTS, true)
}

fn query_fc_list_with_spacing() -> (BTreeSet<String>, BTreeSet<String>) {
    if let Ok(output) = Command::new("fc-list")
        .args(["--format=%{family}\t%{spacing}\n"])
        .output()
    {
        if output.status.success() {
            return parse_fc_list_with_spacing(&String::from_utf8_lossy(&output.stdout));
        }
    }
    (BTreeSet::new(), BTreeSet::new())
}

/// Parses `fc-list --format=%{family}\t%{spacing}\n` output into `(all_families, mono_families)`.
pub fn parse_fc_list_with_spacing(stdout: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut all = BTreeSet::new();
    let mut mono = BTreeSet::new();
    for line in stdout.lines() {
        let (families, spacing) = match line.split_once('\t') {
            Some((f, s)) => (f, s.trim()),
            None => (line, ""),
        };
        if let Some(primary) = families.split(',').next() {
            let clean = primary.trim();
            if !clean.is_empty() {
                all.insert(clean.to_string());
                if spacing == "100" {
                    mono.insert(clean.to_string());
                }
            }
        }
    }
    (all, mono)
}

fn query_fc_list(args: &[&str]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    if let Ok(output) = Command::new("fc-list").args(args).output() {
        if output.status.success() {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                // fc-list can print comma-separated localized family names; take the primary one.
                if let Some(primary) = line.split(',').next() {
                    let clean = primary.trim();
                    if !clean.is_empty() {
                        set.insert(clean.to_string());
                    }
                }
            }
        }
    }
    set
}

/// Parses `fc-list :variable=true --format=%{family}\n` output into a sorted set of
/// installed variable font family names (including localized/alternate aliases reported on
/// each line). Every returned family is guaranteed to have a variable master (`variable=True`),
/// making per-family `variable=true` Fontconfig rules safe with zero risk to static fonts.
pub fn parse_fc_variable_families(stdout: &str) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for line in stdout.lines() {
        for fam in line.split(',') {
            let clean = fam.trim();
            if !clean.is_empty() {
                set.insert(clean.to_string());
            }
        }
    }
    set
}

fn query_fc_variable_families() -> BTreeSet<String> {
    if let Ok(output) = Command::new("fc-list")
        .args([":variable=true", "--format=%{family}\n"])
        .output()
    {
        if output.status.success() {
            return parse_fc_variable_families(&String::from_utf8_lossy(&output.stdout));
        }
    }
    BTreeSet::new()
}

/// Detects a legacy `~/.config/fontconfig/fonts.conf` generated by older `kanso-settings`
/// or `/etc/skel` so it can be retired cleanly once `conf.d/50-kanso-settings.conf` is written.
/// User-authored `fonts.conf` files without Kanso's managed marker are never modified or deleted.
pub fn is_legacy_managed_fontconfig(content: &str) -> bool {
    content.contains("managed atomically by kanso-settings")
}

/// Pure, unit-testable deduplication of raw `fc-list` font families into clean base families.
pub fn filter_base_font_families(
    raw: &BTreeSet<String>,
    mono_raw: &BTreeSet<String>,
    curated: &[&str],
    mono_only: bool,
) -> Vec<String> {
    let mut ordered: Vec<String> = curated.iter().map(|s| (*s).to_string()).collect();
    let mut seen: BTreeSet<String> = ordered.iter().cloned().collect();

    for fam in raw {
        if seen.contains(fam) {
            continue;
        }
        if is_duplicate_or_script_variant(fam, raw, mono_raw, mono_only) {
            continue;
        }
        seen.insert(fam.clone());
        ordered.push(fam.clone());
    }

    ordered
}

fn is_non_text_or_symbol_font(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("emoji")
        || lower.contains("signwriting")
        || lower.contains("music")
        || lower.contains("znamenny")
        || lower.contains("braille")
        || lower.contains("dingbat")
        || lower.contains("symbols")
        || lower.contains(" math")
}

fn is_script_region_suffix(suffix: &str) -> bool {
    let trimmed = suffix.trim();
    if SCRIPT_REGION_SUFFIXES.contains(&trimmed) {
        return true;
    }
    if let Some(stem) = trimmed
        .strip_suffix(" UI")
        .or_else(|| trimmed.strip_suffix(" Looped"))
    {
        return SCRIPT_REGION_SUFFIXES.contains(&stem.trim());
    }
    false
}

fn is_duplicate_or_script_variant(
    name: &str,
    all_raw: &BTreeSet<String>,
    mono_raw: &BTreeSet<String>,
    mono_only: bool,
) -> bool {
    if is_non_text_or_symbol_font(name) {
        return true;
    }

    // Collapse the 200+ Noto per-script/language families into the clean base families;
    // Fontconfig automatically resolves every Unicode script from installed Noto fonts.
    if name.starts_with("Noto ") {
        let keep = if mono_only {
            name == "Noto Sans Mono"
        } else {
            name == "Noto Sans" || name == "Noto Serif"
        };
        if !keep {
            return true;
        }
    }

    // Collapse Nerd Font packaging variants (Mono / Propo / NL) when the base Nerd Font exists.
    for suffix in [" Nerd Font Mono", " Nerd Font Propo"] {
        if let Some(prefix) = name.strip_suffix(suffix) {
            let base = format!("{prefix} Nerd Font");
            if all_raw.contains(&base) {
                return true;
            }
        }
    }
    if name.contains("NL Nerd Font") {
        let base = name.replace("NL Nerd Font", " Nerd Font");
        if all_raw.contains(&base) {
            return true;
        }
    }

    // Keep monospace-only families out of the UI sans/serif picker.
    if !mono_only
        && (mono_raw.contains(name) || name.ends_with(" Mono") || name.contains("Nerd Font"))
    {
        return true;
    }

    // Strip regional/script splits (e.g. `IBM Plex Sans Arabic`, `IBM Plex Sans JP`) and
    // optical sub-variants (`Inter Display`, `Inter Variable`, `IBM Plex Sans Condensed`)
    // whenever their parent base family is installed.
    for (idx, ch) in name.char_indices() {
        if ch == ' ' {
            let prefix = &name[..idx];
            let suffix = name[idx + 1..].trim();
            if all_raw.contains(prefix)
                && (is_script_region_suffix(suffix) || SUBVARIANT_SUFFIXES.contains(&suffix))
            {
                return true;
            }
        }
    }

    false
}

/// Finds installed script/regional companions for a chosen base family (e.g. for `IBM Plex Sans`,
/// returns `IBM Plex Sans Arabic`, `IBM Plex Sans JP`, etc.) so Fontconfig prefers matching
/// family glyphs across every language before falling back to Noto.
pub fn find_script_companions(base_family: &str, all_raw: &BTreeSet<String>) -> Vec<String> {
    let prefix = format!("{base_family} ");
    let mut out = Vec::new();
    for fam in all_raw {
        if let Some(suffix) = fam.strip_prefix(&prefix) {
            // Prefer primary script companions (skip Looped / UI duplicates)
            if SCRIPT_REGION_SUFFIXES.contains(&suffix) && !suffix.contains("Looped") {
                out.push(fam.clone());
            }
        }
    }
    out
}

/// Loads the user's current UI & Monospace font configuration and rendering preset
/// from GTK3 `settings.ini`, `foot.ini`, and `~/.config/kanso/fonts.ini`.
pub fn load_font_config(paths: &KansoPaths) -> FontConfig {
    let mut cfg = FontConfig::default();

    let gtk_text = fs::read_to_string(paths.gtk3_settings_ini()).ok();
    if let Some(ref gtk) = gtk_text {
        if let Some(raw) = get_key(gtk, "Settings", "gtk-font-name") {
            if let Some((fam, sz)) = parse_family_and_size(&raw) {
                cfg.ui_family = fam;
                cfg.ui_size = sz;
            }
        }
        // Fallback inference for pre-existing installs without ~/.config/kanso/fonts.ini
        if let Some(hintstyle) = get_key(gtk, "Settings", "gtk-xft-hintstyle") {
            match hintstyle.trim().to_ascii_lowercase().as_str() {
                "hintnone" => {
                    cfg.rendering_preset = FontRenderingPreset::Soft;
                    cfg.stem_weight = FontRenderingPreset::Soft.default_stem_weight();
                }
                "hintfull" => {
                    cfg.rendering_preset = FontRenderingPreset::CrispV40;
                    cfg.stem_weight = FontRenderingPreset::CrispV40.default_stem_weight();
                }
                _ => {
                    cfg.rendering_preset = FontRenderingPreset::WindowsDense;
                    cfg.stem_weight = FontRenderingPreset::WindowsDense.default_stem_weight();
                }
            }
        }
        if let Some(rgba) = get_key(gtk, "Settings", "gtk-xft-rgba") {
            if let Some(mode) = SubpixelMode::parse(&rgba) {
                cfg.subpixel_mode = mode;
            }
        }
    }

    if let Ok(foot) = fs::read_to_string(paths.foot_ini()) {
        if let Some(raw) = get_key(&foot, "main", "font") {
            if let Some((fam, sz)) = parse_foot_font(&raw) {
                cfg.mono_family = fam;
                cfg.mono_size = sz;
            }
        }
    }

    if let Ok(fonts_ini) = fs::read_to_string(paths.fonts_ini()) {
        if let Some(raw) = get_key(&fonts_ini, "Rendering", "preset") {
            if let Some(preset) = FontRenderingPreset::parse(&raw) {
                cfg.rendering_preset = preset;
            }
        }
        if let Some(raw) = get_key(&fonts_ini, "Rendering", "subpixel") {
            if let Some(mode) = SubpixelMode::parse(&raw) {
                cfg.subpixel_mode = mode;
            }
        }
        if let Some(raw) = get_key(&fonts_ini, "Rendering", "stem_weight") {
            if let Some(weight) = StemWeight::parse(&raw) {
                cfg.stem_weight = weight;
            }
        }
    }

    cfg
}

/// Renders `~/.config/kanso/fonts.ini` persisting structured font rendering preferences.
pub fn render_fonts_ini(cfg: &FontConfig) -> String {
    format!(
        "# Kanso OS — Font rendering preferences (managed by kanso-settings)\n\
[Rendering]\n\
preset={}\n\
subpixel={}\n\
stem_weight={}\n",
        cfg.rendering_preset.as_str(),
        cfg.subpixel_mode.as_str(),
        cfg.stem_weight.as_str()
    )
}

/// Renders `~/.config/environment.d/60-kanso-fonts.conf` for FreeType runtime properties.
pub fn render_freetype_env_conf(cfg: &FontConfig) -> String {
    format!(
        "# Kanso OS — FreeType rendering properties (managed by kanso-settings)\n\
# Loaded by systemd-environment-d-generator, kanso-session, and /etc/profile.d/50-kanso-session.sh.\n\
FREETYPE_PROPERTIES=\"{}\"\n",
        cfg.freetype_properties()
    )
}

/// Applies `FontConfig` atomically across GTK3/4 (`kanso-launcher` included), Qt5/6,
/// fontconfig, FreeType environment.d, foot, swaync, hyprlock, and wayfire `pixdecor`.
pub fn apply_font_config(
    paths: &KansoPaths,
    cfg: &FontConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let ui_fam = cfg.ui_family.trim();
    let mono_fam = cfg.mono_family.trim();
    let ui_sz = cfg.ui_size.clamp(7.0, 24.0);
    let mono_sz = cfg.mono_size.clamp(7.0, 24.0);
    let ui_sz_int = ui_sz.round() as i32;
    let mono_sz_int = mono_sz.round() as i32;
    let preset = cfg.rendering_preset;
    let subpixel = cfg.subpixel_mode;

    // 1. GTK3 & GTK4 settings.ini (font family/size + Xft hinting/antialiasing/subpixel)
    let gtk_font_val = format!("{ui_fam} {ui_sz_int}");
    let gtk_hinting_val = if preset.hinting_enabled() { "1" } else { "0" };
    let gtk_updates = BTreeMap::from([(
        "Settings".to_string(),
        BTreeMap::from([
            ("gtk-font-name".to_string(), gtk_font_val.clone()),
            ("gtk-xft-antialias".to_string(), "1".to_string()),
            ("gtk-xft-hinting".to_string(), gtk_hinting_val.to_string()),
            (
                "gtk-xft-hintstyle".to_string(),
                preset.hintstyle_fc().to_string(),
            ),
            (
                "gtk-xft-rgba".to_string(),
                subpixel.gtk_xft_rgba().to_string(),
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

    // 2. Qt5ct & Qt6ct
    if paths.qt5ct_conf().is_file() {
        let text = fs::read_to_string(paths.qt5ct_conf())?;
        let updates = BTreeMap::from([(
            "Fonts".to_string(),
            BTreeMap::from([
                (
                    "general".to_string(),
                    format!("\"{ui_fam},{ui_sz_int},-1,5,50,0,0,0,0,0\""),
                ),
                (
                    "fixed".to_string(),
                    format!("\"{mono_fam},{mono_sz_int},-1,5,50,0,0,0,0,0\""),
                ),
            ]),
        )]);
        let updated = update_sections(&text, &updates, false);
        actions.push(write_or_plan(&paths.qt5ct_conf(), &updated, dry_run)?);
    }

    if paths.qt6ct_conf().is_file() {
        let text = fs::read_to_string(paths.qt6ct_conf())?;
        let updates = BTreeMap::from([(
            "Fonts".to_string(),
            BTreeMap::from([
                (
                    "general".to_string(),
                    format!("\"{ui_fam},{ui_sz_int},-1,5,400,0,0,0,0,0,0,0,0,0,0,1\""),
                ),
                (
                    "fixed".to_string(),
                    format!("\"{mono_fam},{mono_sz_int},-1,5,400,0,0,0,0,0,0,0,0,0,0,1\""),
                ),
            ]),
        )]);
        let updated = update_sections(&text, &updates, false);
        actions.push(write_or_plan(&paths.qt6ct_conf(), &updated, dry_run)?);
    }

    // 3. Fontconfig (~/.config/fontconfig/conf.d/50-kanso-settings.conf) with automatic
    //    multilingual companions, rendering rules & per-family variable=true rules for all
    //    installed variable fonts (leaving ~/.config/fontconfig/fonts.conf free for user overrides).
    let installed_all = query_fc_list(&["--format=%{family}\n"]);
    let companions = find_script_companions(ui_fam, &installed_all);
    let variable_families = query_fc_variable_families();
    let fc_xml = render_fontconfig_xml_with_variable_families(
        ui_fam,
        mono_fam,
        &companions,
        preset,
        subpixel,
        &variable_families,
    );
    actions.push(write_or_plan(&paths.fontconfig_xml(), &fc_xml, dry_run)?);

    // 3a. Migrate away from legacy kanso-managed ~/.config/fontconfig/fonts.conf so it cannot
    //     shadow conf.d/50-kanso-settings.conf (loaded earlier by /etc/fonts/conf.d/50-user.conf).
    //     Any hand-authored user fonts.conf without Kanso's managed marker is preserved untouched.
    let legacy_fc = paths.legacy_fontconfig_xml();
    if legacy_fc.is_file() {
        if let Ok(legacy_text) = fs::read_to_string(&legacy_fc) {
            if is_legacy_managed_fontconfig(&legacy_text) {
                if dry_run {
                    actions.push(format!("[DRY-RUN] remove legacy {}", legacy_fc.display()));
                } else {
                    fs::remove_file(&legacy_fc)?;
                    actions.push(format!("[REMOVED] {}", legacy_fc.display()));
                }
            }
        }
    }

    // 3b. Structured font rendering state (~/.config/kanso/fonts.ini)
    let fonts_ini_content = render_fonts_ini(cfg);
    actions.push(write_or_plan(
        &paths.fonts_ini(),
        &fonts_ini_content,
        dry_run,
    )?);

    // 3c. FreeType runtime properties (~/.config/environment.d/60-kanso-fonts.conf)
    let ft_env_content = render_freetype_env_conf(cfg);
    let ft_env_action = write_or_plan(&paths.freetype_env_conf(), &ft_env_content, dry_run)?;
    let ft_env_changed = ft_env_action.starts_with("[UPDATED]");
    actions.push(ft_env_action);

    // 4. Foot terminal
    if paths.foot_ini().is_file() {
        let text = fs::read_to_string(paths.foot_ini())?;
        let foot_val = format!("{mono_fam}:size={mono_sz:.1}");
        let updates = BTreeMap::from([(
            "main".to_string(),
            BTreeMap::from([("font".to_string(), foot_val)]),
        )]);
        let updated = update_sections(&text, &updates, false);
        actions.push(write_or_plan(&paths.foot_ini(), &updated, dry_run)?);
    }

    // 5. SwayNC style.css
    if paths.swaync_style().is_file() {
        let text = fs::read_to_string(paths.swaync_style())?;
        let updated = replace_css_font_family(&text, ui_fam);
        actions.push(write_or_plan(&paths.swaync_style(), &updated, dry_run)?);
    }

    // 6. Wayfire pixdecor & scale header title_font (mirrors .kanso-window-title scale from typography.css)
    if paths.wayfire_ini().is_file() {
        let text = fs::read_to_string(paths.wayfire_ini())?;
        let window_title_scale = crate::typography::window_title_scale(paths);
        let title_pt = ((ui_sz * window_title_scale).round() as i32).max(1);
        let title_px = (((title_pt as f64) * 96.0 / 72.0).round() as i32).clamp(9, 28);
        let title_font_val = format!("{ui_fam} Bold {title_pt}");
        let scale_title_font = format!("{ui_fam} Bold");
        let updates = BTreeMap::from([
            (
                "pixdecor".to_string(),
                BTreeMap::from([("title_font".to_string(), title_font_val)]),
            ),
            (
                "scale".to_string(),
                BTreeMap::from([
                    ("title_font".to_string(), scale_title_font),
                    ("title_font_size".to_string(), title_px.to_string()),
                ]),
            ),
        ]);
        let updated = update_sections(&text, &updates, true);
        actions.push(write_or_plan(&paths.wayfire_ini(), &updated, dry_run)?);
    }

    // 7. Hyprlock font_family + scaled clock font_size (64 at 10pt reference)
    if paths.hyprlock_conf().is_file() {
        let text = fs::read_to_string(paths.hyprlock_conf())?;
        let lock_clock_px = ((64.0 * ui_sz / 10.0).round() as i32).clamp(32, 128);
        let updated = replace_hyprlock_font(&text, ui_fam, lock_clock_px);
        actions.push(write_or_plan(&paths.hyprlock_conf(), &updated, dry_run)?);
    }

    // 8. Live desktop portal / gsettings + systemd user env + swaync/kanso-launcher/kanso-switcher reload
    let mono_gsettings = format!("{mono_fam} {mono_sz_int}");
    let ft_props = cfg.freetype_properties();
    let ft_env_arg = format!("FREETYPE_PROPERTIES={ft_props}");
    let cmds: &[(&str, &[&str])] = &[
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "font-name",
                &gtk_font_val,
            ],
        ),
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "monospace-font-name",
                &mono_gsettings,
            ],
        ),
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "font-rendering",
                "manual",
            ],
        ),
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "font-hinting",
                preset.hinting_gsettings(),
            ],
        ),
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "font-antialiasing",
                subpixel.gsettings_antialiasing(),
            ],
        ),
        (
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "font-rgba-order",
                subpixel.gsettings_rgba_order(),
            ],
        ),
        ("systemctl", &["--user", "set-environment", &ft_env_arg]),
    ];

    for (bin, args) in cmds {
        if dry_run {
            actions.push(format!("[DRY-RUN] exec {bin} {}", args.join(" ")));
        } else if paths.is_live_home() {
            let _ = Command::new(bin).args(*args).status();
        }
    }

    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec dbus-update-activation-environment --systemd {ft_env_arg}"
        ));
    } else if paths.is_live_home() {
        let _ = Command::new("dbus-update-activation-environment")
            .args(["--systemd", "FREETYPE_PROPERTIES"])
            .env("FREETYPE_PROPERTIES", &ft_props)
            .status();
    }

    // Reload or restart shell daemons so they inherit updated FREETYPE_PROPERTIES immediately.
    if ft_env_changed {
        if dry_run {
            actions.push(
                "[DRY-RUN] restart kanso-launcher, kanso-switcher, kanso-notifications, kanso-volume, kanso-calendar, kanso-window-menu"
                    .to_string(),
            );
        } else if paths.is_live_home() {
            if restart_shell_daemon_if_running(
                "kanso-launcher.service",
                r"^(/usr/bin/)?kanso-launcher-daemon($| )",
                &["kanso-launcher", "quit"],
                &["/usr/bin/kanso-launcher", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-launcher-daemon".to_string());
            }
            if restart_shell_daemon_if_running(
                "kanso-switcher.service",
                r"^(/usr/bin/)?kanso-switcher-daemon($| )",
                &["kanso-switcher", "quit"],
                &["/usr/bin/kanso-switcher", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-switcher-daemon".to_string());
            }
            if restart_shell_daemon_if_running(
                "kanso-notifications.service",
                r"^(/usr/bin/)?kanso-notifications-daemon($| )",
                &["kanso-notifications", "quit"],
                &["/usr/bin/kanso-notifications", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-notifications-daemon".to_string());
            }
            if restart_shell_daemon_if_running(
                "kanso-volume.service",
                r"^(/usr/bin/)?kanso-volume-daemon($| )",
                &["kanso-volume", "quit"],
                &["/usr/bin/kanso-volume", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-volume-daemon".to_string());
            }
            if restart_shell_daemon_if_running(
                "kanso-calendar.service",
                r"^(/usr/bin/)?kanso-calendar-daemon($| )",
                &["kanso-calendar", "quit"],
                &["/usr/bin/kanso-calendar", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-calendar-daemon".to_string());
            }
            if restart_shell_daemon_if_running(
                "kanso-window-menu.service",
                r"^(/usr/bin/)?kanso-window-menu-daemon($| )",
                &["kanso-window-menu", "quit"],
                &["/usr/bin/kanso-window-menu", "daemon"],
            ) {
                actions.push("[RESTARTED] kanso-window-menu-daemon".to_string());
            }
        }
    } else {
        let reload_cmds: &[(&str, &[&str])] = &[
            ("kanso-notifications", &["reload"]),
            ("kanso-launcher", &["reload"]),
            ("kanso-switcher", &["reload"]),
            ("kanso-volume", &["reload"]),
            ("kanso-calendar", &["reload"]),
            ("kanso-window-menu", &["reload"]),
        ];
        for (bin, args) in reload_cmds {
            if dry_run {
                actions.push(format!("[DRY-RUN] exec {bin} {}", args.join(" ")));
            } else if paths.is_live_home() {
                let _ = Command::new(bin).args(*args).status();
            }
        }
    }

    // 9. Taskbar (sfwbar.config) font family sync + automatic legacy px -> rem upgrade.
    // Restart sfwbar if sfwbar.config changed or FreeType properties changed (systemd-run inherits updated env).
    if paths.sfwbar_config().is_file() {
        let mut tb = crate::taskbar::load_taskbar_config(paths);
        tb.font_family = ui_fam.to_string();
        let sfwbar_actions =
            crate::taskbar::apply_taskbar_config_with_restart(paths, &tb, dry_run, false)?;
        let sfwbar_changed = sfwbar_actions.iter().any(|a| a.starts_with("[UPDATED]"));
        actions.extend(sfwbar_actions);
        if (sfwbar_changed || ft_env_changed) && !dry_run && paths.is_live_home() {
            crate::taskbar::restart_sfwbar()?;
            actions.push("[RESTARTED] sfwbar".to_string());
        }
    }

    Ok(actions)
}

/// Restarts a running Kanso shell daemon via its managed `systemd --user` service
/// (falling back to `systemd-run --user --collect --no-block --property=KillMode=process`)
/// so it immediately inherits the updated `systemctl --user` environment (including `FREETYPE_PROPERTIES`).
/// Uses `pgrep -f` in the fallback path because Linux truncates `/proc/<pid>/comm` at 15 characters
/// (so `pgrep -x` cannot match `kanso-launcher-daemon` or `kanso-switcher-daemon`).
fn restart_shell_daemon_if_running(
    systemd_unit: &str,
    cmdline_pattern: &str,
    stop_argv: &[&str],
    start_argv: &[&str],
) -> bool {
    if crate::systemd_user::user_unit_active(systemd_unit) {
        return crate::systemd_user::restart_user_unit_resetting_limit(systemd_unit);
    }

    let is_running = || {
        Command::new("pgrep")
            .args(["-f", cmdline_pattern])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    if !is_running() || stop_argv.is_empty() || start_argv.is_empty() {
        return false;
    }

    let _ = Command::new(stop_argv[0])
        .args(&stop_argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    for _ in 0..20 {
        if !is_running() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }

    Command::new("systemd-run")
        .args([
            "--user",
            "--collect",
            "--no-block",
            "--property=KillMode=process",
        ])
        .args(start_argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn render_fontconfig_xml(ui_family: &str, mono_family: &str) -> String {
    render_fontconfig_xml_with_companions(ui_family, mono_family, &[])
}

pub fn render_fontconfig_xml_with_companions(
    ui_family: &str,
    mono_family: &str,
    ui_companions: &[String],
) -> String {
    render_fontconfig_xml_full(
        ui_family,
        mono_family,
        ui_companions,
        FontRenderingPreset::default(),
        SubpixelMode::default(),
    )
}

pub fn render_fontconfig_xml_full(
    ui_family: &str,
    mono_family: &str,
    ui_companions: &[String],
    preset: FontRenderingPreset,
    subpixel: SubpixelMode,
) -> String {
    render_fontconfig_xml_with_variable_families(
        ui_family,
        mono_family,
        ui_companions,
        preset,
        subpixel,
        &BTreeSet::new(),
    )
}

pub fn render_fontconfig_xml_with_variable_families(
    ui_family: &str,
    mono_family: &str,
    ui_companions: &[String],
    preset: FontRenderingPreset,
    subpixel: SubpixelMode,
    variable_families: &BTreeSet<String>,
) -> String {
    let mut ui_list = vec![ui_family.to_string()];
    for comp in ui_companions {
        if !ui_list.iter().any(|f| f == comp) {
            ui_list.push(comp.clone());
        }
    }
    for fallback in [
        "Google Sans",
        "Plus Jakarta Sans",
        "Inter",
        "Noto Sans",
        "Noto Color Emoji",
    ] {
        if !ui_list.iter().any(|f| f == fallback) {
            ui_list.push(fallback.to_string());
        }
    }

    let mut mono_list = vec![mono_family.to_string()];
    for fallback in [
        "JetBrainsMono Nerd Font",
        "CaskaydiaCove Nerd Font",
        "IBM Plex Mono",
        "Noto Sans",
        "Noto Color Emoji",
    ] {
        if !mono_list.iter().any(|f| f == fallback) {
            mono_list.push(fallback.to_string());
        }
    }

    let ui_xml: String = ui_list
        .iter()
        .map(|f| format!("      <family>{}</family>\n", xml_escape(f)))
        .collect();
    let mono_xml: String = mono_list
        .iter()
        .map(|f| format!("      <family>{}</family>\n", xml_escape(f)))
        .collect();

    // If the selected UI family has regional/script companions (e.g. IBM Plex Sans -> JP/KR/Arabic),
    // bind them directly onto the chosen family alias so every language inherits the selected font automatically.
    let family_companion_block = if ui_companions.is_empty() {
        String::new()
    } else {
        let mut fam_pref = vec![ui_family.to_string()];
        for comp in ui_companions {
            if !fam_pref.iter().any(|f| f == comp) {
                fam_pref.push(comp.clone());
            }
        }
        for fallback in ["Noto Sans", "Noto Color Emoji"] {
            if !fam_pref.iter().any(|f| f == fallback) {
                fam_pref.push(fallback.to_string());
            }
        }
        let fam_xml: String = fam_pref
            .iter()
            .map(|f| format!("      <family>{}</family>\n", xml_escape(f)))
            .collect();
        format!(
            "  <alias>\n\
    <family>{}</family>\n\
    <prefer>\n\
{fam_xml}\
    </prefer>\n\
  </alias>\n",
            xml_escape(ui_family)
        )
    };

    let hinting_bool = if preset.hinting_enabled() {
        "true"
    } else {
        "false"
    };
    let hintstyle = preset.hintstyle_fc();
    let rgba = subpixel.fc_rgba();
    let lcdfilter = preset.lcdfilter_fc();

    // Emit strictly per-family variable=true rules for installed variable fonts so Fontconfig
    // resolves continuous weights (e.g. CSS 350/550) to the variable master (index=0) instead of
    // snapping to coarse static named instances. Never set variable=true globally: FC_VARIABLE
    // outranks both FC_FAMILY and FC_CHARSET in Fontconfig's matcher.
    // - `qual="first"` ensures static fonts whose fallback list expands `sans-serif` to a
    //   variable family (e.g. Noto Sans -> Google Sans fallback) are never hijacked.
    // - `<test name="charset" qual="all" compare="eq"><charset><int>0</int></charset></test>`
    //   is vacuously true when no `charset` is present on the pattern and false during
    //   single-glyph fallback queries (emoji/CJK), preserving fallback to static fonts.
    let variable_rules_block = if variable_families.is_empty() {
        String::new()
    } else {
        let mut buf = String::from(
            "  <!-- Preserve continuous variable-font weights per installed variable family -->\n",
        );
        for fam in variable_families {
            let clean = fam.trim();
            if clean.is_empty() {
                continue;
            }
            buf.push_str(&format!(
                "  <match target=\"pattern\">\n\
    <test name=\"family\" qual=\"first\" compare=\"eq\"><string>{}</string></test>\n\
    <test name=\"charset\" qual=\"all\" compare=\"eq\"><charset><int>0</int></charset></test>\n\
    <edit name=\"variable\" mode=\"assign\"><bool>true</bool></edit>\n\
  </match>\n",
                xml_escape(clean)
            ));
        }
        buf
    };

    format!(
        "<?xml version=\"1.0\"?>\n\
<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
<!-- Kanso OS — Default system-wide font aliases & rendering (managed atomically by kanso-settings) -->\n\
<!-- Loaded before ~/.config/fontconfig/fonts.conf via /etc/fonts/conf.d/50-user.conf so manual user overrides are preserved. -->\n\
<fontconfig>\n\
{family_companion_block}\
  <alias>\n\
    <family>sans-serif</family>\n\
    <prefer>\n\
{ui_xml}\
    </prefer>\n\
  </alias>\n\
  <alias>\n\
    <family>monospace</family>\n\
    <prefer>\n\
{mono_xml}\
    </prefer>\n\
  </alias>\n\
  <alias>\n\
    <family>emoji</family>\n\
    <prefer>\n\
      <family>Noto Color Emoji</family>\n\
    </prefer>\n\
  </alias>\n\
  <match target=\"font\">\n\
    <edit name=\"antialias\" mode=\"assign\"><bool>true</bool></edit>\n\
    <edit name=\"hinting\" mode=\"assign\"><bool>{hinting_bool}</bool></edit>\n\
    <edit name=\"hintstyle\" mode=\"assign\"><const>{hintstyle}</const></edit>\n\
    <edit name=\"autohint\" mode=\"assign\"><bool>false</bool></edit>\n\
    <edit name=\"rgba\" mode=\"assign\"><const>{rgba}</const></edit>\n\
    <edit name=\"lcdfilter\" mode=\"assign\"><const>{lcdfilter}</const></edit>\n\
    <edit name=\"embeddedbitmap\" mode=\"assign\"><bool>false</bool></edit>\n\
  </match>\n\
{variable_rules_block}\
</fontconfig>\n"
    )
}

fn parse_family_and_size(raw: &str) -> Option<(String, f64)> {
    let trimmed = raw.trim();
    let (fam, sz_str) = trimmed.rsplit_once(char::is_whitespace)?;
    let sz = sz_str.trim().parse::<f64>().ok()?;
    let fam = fam.trim();
    if fam.is_empty() {
        return None;
    }
    Some((fam.to_string(), sz))
}

fn parse_foot_font(raw: &str) -> Option<(String, f64)> {
    let trimmed = raw.trim();
    if let Some((fam, rest)) = trimmed.split_once(":size=") {
        let sz = rest
            .split(':')
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())?;
        return Some((fam.trim().to_string(), sz));
    }
    None
}

fn replace_css_font_family(text: &str, ui_family: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("font-family:") {
            let indent = &line[..line.len() - trimmed.len()];
            out.push(format!("{indent}font-family: \"{ui_family}\", sans-serif;"));
        } else {
            out.push(line.to_string());
        }
    }
    let mut res = out.join("\n");
    if !res.ends_with('\n') {
        res.push('\n');
    }
    res
}

fn replace_hyprlock_font(text: &str, ui_family: &str, font_size: i32) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("font_family") && trimmed.contains('=') {
            let indent = &line[..line.len() - trimmed.len()];
            out.push(format!("{indent}font_family = {ui_family}"));
        } else if trimmed.starts_with("font_size") && trimmed.contains('=') {
            let indent = &line[..line.len() - trimmed.len()];
            out.push(format!("{indent}font_size = {font_size}"));
        } else {
            out.push(line.to_string());
        }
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
    fn filters_regional_script_and_subvariant_font_duplicates() {
        let raw: BTreeSet<String> = [
            "Adwaita Mono",
            "Adwaita Sans",
            "Carlito",
            "CaskaydiaCove Nerd Font",
            "CaskaydiaCove Nerd Font Mono",
            "CaskaydiaCove Nerd Font Propo",
            "DejaVu Math TeX Gyre",
            "DejaVu Sans",
            "DejaVu Sans Mono",
            "DejaVu Serif",
            "Geist",
            "Google Sans",
            "IBM Plex Mono",
            "IBM Plex Sans",
            "IBM Plex Sans Arabic",
            "IBM Plex Sans Condensed",
            "IBM Plex Sans Devanagari",
            "IBM Plex Sans Hebrew",
            "IBM Plex Sans JP",
            "IBM Plex Sans KR",
            "IBM Plex Sans TC",
            "IBM Plex Sans Thai",
            "IBM Plex Sans Thai Looped",
            "IBM Plex Serif",
            "Inter",
            "Inter Display",
            "Inter Variable",
            "JetBrainsMono Nerd Font",
            "JetBrainsMono Nerd Font Mono",
            "JetBrainsMono Nerd Font Propo",
            "JetBrainsMonoNL Nerd Font",
            "JetBrainsMonoNL Nerd Font Mono",
            "Noto Color Emoji",
            "Noto Kufi Arabic",
            "Noto Music",
            "Noto Naskh Arabic",
            "Noto Sans",
            "Noto Sans Arabic",
            "Noto Sans Bengali",
            "Noto Sans SignWriting",
            "Noto Serif",
            "Noto Serif Armenian",
            "Outfit",
            "Plus Jakarta Sans",
            "Roboto",
            "Ubuntu",
            "Ubuntu Condensed",
            "Ubuntu Mono",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let mono_raw: BTreeSet<String> = [
            "Adwaita Mono",
            "CaskaydiaCove Nerd Font",
            "CaskaydiaCove Nerd Font Mono",
            "DejaVu Sans Mono",
            "IBM Plex Mono",
            "JetBrainsMono Nerd Font",
            "JetBrainsMono Nerd Font Mono",
            "JetBrainsMonoNL Nerd Font",
            "Noto Color Emoji",
            "Noto Sans SignWriting",
            "Ubuntu Mono",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let ui = filter_base_font_families(&raw, &mono_raw, CURATED_UI_FONTS, false);
        assert_eq!(
            ui,
            vec![
                "Google Sans",
                "Plus Jakarta Sans",
                "Geist",
                "Outfit",
                "Inter",
                "Ubuntu",
                "Carlito",
                "DejaVu Sans",
                "IBM Plex Sans",
                "Noto Sans",
                "Adwaita Sans",
                "DejaVu Serif",
                "IBM Plex Serif",
                "Noto Serif",
                "Roboto",
            ]
        );

        let mono = filter_base_font_families(&mono_raw, &mono_raw, CURATED_MONO_FONTS, true);
        assert_eq!(
            mono,
            vec![
                "JetBrainsMono Nerd Font",
                "CaskaydiaCove Nerd Font",
                "IBM Plex Mono",
                "Adwaita Mono",
                "DejaVu Sans Mono",
                "Ubuntu Mono",
            ]
        );

        let companions = find_script_companions("IBM Plex Sans", &raw);
        assert!(companions.contains(&"IBM Plex Sans Arabic".to_string()));
        assert!(companions.contains(&"IBM Plex Sans JP".to_string()));
        assert!(!companions.contains(&"IBM Plex Sans Condensed".to_string()));
        assert!(!companions.contains(&"IBM Plex Sans Thai Looped".to_string()));

        let xml =
            render_fontconfig_xml_with_companions("IBM Plex Sans", "IBM Plex Mono", &companions);
        assert!(xml.contains("<family>IBM Plex Sans</family>"));
        assert!(xml.contains("<family>IBM Plex Sans JP</family>"));
        assert!(xml.contains("<family>Noto Sans</family>"));
    }

    #[test]
    fn atomic_font_sync_updates_all_targets_and_preserves_valid_xml() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        for p in [
            paths.gtk3_settings_ini(),
            paths.gtk4_settings_ini(),
            paths.qt5ct_conf(),
            paths.qt6ct_conf(),
            paths.foot_ini(),
            paths.swaync_style(),
            paths.wayfire_ini(),
            paths.hyprlock_conf(),
            paths.sfwbar_config(),
        ] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-font-name=Plus Jakarta Sans 10\n",
        )
        .unwrap();
        fs::write(
            paths.gtk4_settings_ini(),
            "[Settings]\ngtk-font-name=Plus Jakarta Sans 10\n",
        )
        .unwrap();
        fs::write(paths.qt5ct_conf(), "[Fonts]\ngeneral=\"Plus Jakarta Sans,10,-1,5,50,0,0,0,0,0\"\nfixed=\"JetBrainsMono Nerd Font,10,-1,5,50,0,0,0,0,0\"\n").unwrap();
        fs::write(paths.qt6ct_conf(), "[Fonts]\ngeneral=\"Plus Jakarta Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\"\nfixed=\"JetBrainsMono Nerd Font,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\"\n").unwrap();
        fs::write(
            paths.foot_ini(),
            "include=~/.config/foot/theme.ini\n\n[main]\nfont=JetBrainsMono Nerd Font:size=10.5\n",
        )
        .unwrap();
        fs::write(
            paths.swaync_style(),
            "* {\n    font-family: \"Plus Jakarta Sans\", sans-serif;\n}\n",
        )
        .unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[pixdecor]\ntitle_font = Plus Jakarta Sans 10\n",
        )
        .unwrap();
        fs::write(
            paths.hyprlock_conf(),
            "label {\n    font_size = 64\n    font_family = Google Sans\n}\n",
        )
        .unwrap();
        fs::write(
            paths.sfwbar_config(),
            "#Api2\nbar {}\n#CSS\nlabel {\n  font-family: \"Google Sans\", sans-serif;\n  font-size: 16px;\n  color: @kanso_fg;\n}\n",
        )
        .unwrap();

        let next = FontConfig {
            ui_family: "Inter".into(),
            ui_size: 11.0,
            mono_family: "IBM Plex Mono".into(),
            mono_size: 11.5,
            rendering_preset: FontRenderingPreset::WindowsDense,
            subpixel_mode: SubpixelMode::Grayscale,
            stem_weight: StemWeight::Balanced,
        };

        let actions = apply_font_config(&paths, &next, false).unwrap();
        assert!(actions.len() >= 9);

        let reloaded = load_font_config(&paths);
        assert_eq!(reloaded.ui_family, "Inter");
        assert!((reloaded.ui_size - 11.0).abs() < 0.01);
        assert_eq!(reloaded.mono_family, "IBM Plex Mono");
        assert!((reloaded.mono_size - 11.5).abs() < 0.01);
        assert_eq!(reloaded.rendering_preset, FontRenderingPreset::WindowsDense);
        assert_eq!(reloaded.subpixel_mode, SubpixelMode::Grayscale);
        assert_eq!(reloaded.stem_weight, StemWeight::Balanced);

        let fc = fs::read_to_string(paths.fontconfig_xml()).unwrap();
        assert!(fc.contains("<family>Inter</family>"));
        assert!(fc.contains("<family>IBM Plex Mono</family>"));
        assert!(fc.contains("<const>hintslight</const>"));
        assert!(fc.contains("<const>lcdlight</const>"));
        assert!(fc.contains("<const>none</const>"));

        let gtk3 = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert!(gtk3.contains("gtk-xft-hinting=1"));
        assert!(gtk3.contains("gtk-xft-hintstyle=hintslight"));
        assert!(gtk3.contains("gtk-xft-rgba=none"));

        let ft_env = fs::read_to_string(paths.freetype_env_conf()).unwrap();
        assert!(ft_env.contains("truetype:interpreter-version=40"));
        assert!(ft_env.contains("autofitter:no-stem-darkening=0"));
        assert!(ft_env.contains("autofitter:darkening-parameters=500,320,1000,220,1500,120,2000,0"));
        assert!(ft_env.contains("cff:no-stem-darkening=0"));

        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("title_font = Inter Bold 11"));
        assert!(fs::read_to_string(paths.swaync_style())
            .unwrap()
            .contains("\"Inter\""));
        let hypr = fs::read_to_string(paths.hyprlock_conf()).unwrap();
        assert!(hypr.contains("font_family = Inter"));
        assert!(hypr.contains("font_size = 70"));
        let sfw = fs::read_to_string(paths.sfwbar_config()).unwrap();
        assert!(sfw.contains("font-family: \"Inter\", sans-serif;"));
        assert!(sfw.contains("font-size: 1.2rem;"));

        // Proportional 1.0x window-title scaling at 14pt -> Inter Bold 14 and
        // size-only update leaves sfwbar.config unchanged (live rem scaling).
        let larger = FontConfig {
            ui_size: 14.0,
            ..next
        };
        let actions2 = apply_font_config(&paths, &larger, false).unwrap();
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("title_font = Inter Bold 14"));
        assert!(fs::read_to_string(paths.hyprlock_conf())
            .unwrap()
            .contains("font_size = 90"));
        assert!(actions2
            .iter()
            .any(|a| a.starts_with("[UNCHANGED]") && a.contains("sfwbar.config")));

        // Custom .kanso-window-title scale in ~/.config/kanso/typography.css drives pixdecor title_font.
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.typography_css(),
            ".kanso-window-title { font-size: 1.5rem; font-weight: 700; }\n",
        )
        .unwrap();
        let custom_base = FontConfig {
            ui_size: 10.0,
            ..larger
        };
        apply_font_config(&paths, &custom_base, false).unwrap();
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("title_font = Inter Bold 15"));
    }

    #[test]
    fn rendering_presets_generate_expected_freetype_and_fontconfig_rules() {
        // 1. Default WindowsDense + Balanced stem darkening
        let def = FontConfig::default();
        assert_eq!(def.rendering_preset, FontRenderingPreset::WindowsDense);
        assert_eq!(def.stem_weight, StemWeight::Balanced);
        let def_props = def.freetype_properties();
        assert!(def_props.starts_with("truetype:interpreter-version=40 "));
        assert!(def_props.contains("autofitter:no-stem-darkening=0"));
        assert!(
            def_props.contains("autofitter:darkening-parameters=500,320,1000,220,1500,120,2000,0")
        );
        let fc_def = render_fontconfig_xml_full(
            &def.ui_family,
            &def.mono_family,
            &[],
            def.rendering_preset,
            def.subpixel_mode,
        );
        assert!(fc_def.contains("<const>hintslight</const>"));
        assert!(fc_def.contains("<const>lcdlight</const>"));
        assert!(fc_def.contains("<const>rgb</const>"));

        // 1b. Smooth (Linux) with stem darkening off
        let smooth = FontConfig {
            rendering_preset: FontRenderingPreset::Smooth,
            stem_weight: StemWeight::Default,
            ..FontConfig::default()
        };
        assert_eq!(
            smooth.freetype_properties(),
            "truetype:interpreter-version=40"
        );
        let fc_smooth = render_fontconfig_xml_full(
            &smooth.ui_family,
            &smooth.mono_family,
            &[],
            smooth.rendering_preset,
            smooth.subpixel_mode,
        );
        assert!(fc_smooth.contains("<const>hintslight</const>"));
        assert!(fc_smooth.contains("<const>lcddefault</const>"));
        assert!(fc_smooth.contains("<const>rgb</const>"));

        // 2. Windows Dense with Strong stem darkening
        let win_strong = FontConfig {
            rendering_preset: FontRenderingPreset::WindowsDense,
            subpixel_mode: SubpixelMode::Rgb,
            stem_weight: StemWeight::Strong,
            ..FontConfig::default()
        };
        let props = win_strong.freetype_properties();
        assert!(props.contains("autofitter:no-stem-darkening=0"));
        assert!(props.contains("autofitter:darkening-parameters=500,400,1000,275,1667,275,2333,0"));

        // 3. Classic GDI v35 ignores autofitter stem darkening and pins v35
        let classic = FontConfig {
            rendering_preset: FontRenderingPreset::ClassicV35,
            subpixel_mode: SubpixelMode::Bgr,
            stem_weight: StemWeight::Strong,
            ..FontConfig::default()
        };
        assert_eq!(
            classic.freetype_properties(),
            "truetype:interpreter-version=35"
        );
        let fc_classic = render_fontconfig_xml_full(
            &classic.ui_family,
            &classic.mono_family,
            &[],
            classic.rendering_preset,
            classic.subpixel_mode,
        );
        assert!(fc_classic.contains("<const>hintfull</const>"));
        assert!(fc_classic.contains("<const>lcdlight</const>"));
        assert!(fc_classic.contains("<const>bgr</const>"));

        // 4. Soft (macOS / HiDPI) disables hinting
        let soft = FontConfig {
            rendering_preset: FontRenderingPreset::Soft,
            subpixel_mode: SubpixelMode::Grayscale,
            stem_weight: StemWeight::Default,
            ..FontConfig::default()
        };
        let fc_soft = render_fontconfig_xml_full(
            &soft.ui_family,
            &soft.mono_family,
            &[],
            soft.rendering_preset,
            soft.subpixel_mode,
        );
        assert!(
            fc_soft.contains("<edit name=\"hinting\" mode=\"assign\"><bool>false</bool></edit>")
        );
        assert!(fc_soft.contains("<const>hintnone</const>"));
        assert!(fc_soft.contains("<const>none</const>"));
    }

    #[test]
    fn load_font_config_infers_legacy_gtk_rendering_without_fonts_ini() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.gtk3_settings_ini().parent().unwrap()).unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-font-name=Inter 11\ngtk-xft-hintstyle=hintnone\ngtk-xft-rgba=none\n",
        )
        .unwrap();

        let loaded = load_font_config(&paths);
        assert_eq!(loaded.ui_family, "Inter");
        assert!((loaded.ui_size - 11.0).abs() < 0.01);
        assert_eq!(loaded.rendering_preset, FontRenderingPreset::Soft);
        assert_eq!(loaded.subpixel_mode, SubpixelMode::Grayscale);
        assert_eq!(loaded.stem_weight, StemWeight::Default);
    }

    #[test]
    fn parses_single_pass_fc_list_spacing_output() {
        let sample = "\
Google Sans,Google Sans Medium\t
IBM Plex Mono\t100
JetBrainsMono Nerd Font,JetBrainsMono NF\t100
Inter Variable\t
Noto Sans Arabic\t
";
        let (all, mono) = parse_fc_list_with_spacing(sample);
        assert!(all.contains("Google Sans"));
        assert!(all.contains("IBM Plex Mono"));
        assert!(all.contains("JetBrainsMono Nerd Font"));
        assert!(all.contains("Inter Variable"));
        assert!(!mono.contains("Google Sans"));
        assert!(mono.contains("IBM Plex Mono"));
        assert!(mono.contains("JetBrainsMono Nerd Font"));
    }

    #[test]
    fn emits_scoped_per_family_variable_rules_without_global_override() {
        let sample = "\
Google Sans
Google Sans Flex,Google Sans Flex Alt
Google Sans Code
Inter Variable
Adwaita Sans
";
        let vars = parse_fc_variable_families(sample);
        assert!(vars.contains("Google Sans"));
        assert!(vars.contains("Google Sans Flex"));
        assert!(vars.contains("Google Sans Flex Alt"));
        assert!(vars.contains("Google Sans Code"));
        assert!(vars.contains("Inter Variable"));
        assert!(vars.contains("Adwaita Sans"));

        let xml = render_fontconfig_xml_with_variable_families(
            "Google Sans",
            "JetBrainsMono Nerd Font",
            &[],
            FontRenderingPreset::Smooth,
            SubpixelMode::Rgb,
            &vars,
        );
        assert!(xml.contains(
            "<test name=\"family\" qual=\"first\" compare=\"eq\"><string>Google Sans Flex</string></test>"
        ));
        assert!(xml.contains(
            "<test name=\"family\" qual=\"first\" compare=\"eq\"><string>Inter Variable</string></test>"
        ));
        assert!(xml.contains(
            "<test name=\"charset\" qual=\"all\" compare=\"eq\"><charset><int>0</int></charset></test>"
        ));
        assert!(xml.contains("<edit name=\"variable\" mode=\"assign\"><bool>true</bool></edit>"));
        // Every <match target="pattern"> block must be scoped to qual="first" family + absent-charset guard.
        let pattern_count = xml.matches("<match target=\"pattern\">").count();
        let test_count = xml
            .matches("<test name=\"family\" qual=\"first\" compare=\"eq\">")
            .count();
        let charset_guard_count = xml
            .matches("<test name=\"charset\" qual=\"all\" compare=\"eq\"><charset><int>0</int></charset></test>")
            .count();
        assert_eq!(pattern_count, vars.len());
        assert_eq!(test_count, vars.len());
        assert_eq!(charset_guard_count, vars.len());
        // Static-only families must never get a variable=true rule.
        assert!(!xml.contains("<string>JetBrainsMono Nerd Font</string>"));
    }

    #[test]
    fn retires_legacy_managed_fonts_conf_and_preserves_custom_user_fonts_conf() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.legacy_fontconfig_xml().parent().unwrap()).unwrap();

        // 1. Legacy kanso-managed fonts.conf is removed during apply so it cannot shadow conf.d/50-kanso-settings.conf
        fs::write(
            paths.legacy_fontconfig_xml(),
            "<?xml version=\"1.0\"?>\n<!-- Kanso OS — Default system-wide font aliases & rendering (managed atomically by kanso-settings) -->\n<fontconfig/>\n",
        )
        .unwrap();
        let cfg = FontConfig::default();
        let dry_actions = apply_font_config(&paths, &cfg, true).unwrap();
        assert!(dry_actions
            .iter()
            .any(|a| a.starts_with("[DRY-RUN] remove legacy")));
        assert!(paths.legacy_fontconfig_xml().is_file());

        let actions = apply_font_config(&paths, &cfg, false).unwrap();
        assert!(actions.iter().any(|a| a.starts_with("[REMOVED]")));
        assert!(!paths.legacy_fontconfig_xml().exists());
        assert!(paths.fontconfig_xml().is_file());
        assert!(paths
            .fontconfig_xml()
            .ends_with("fontconfig/conf.d/50-kanso-settings.conf"));

        // 2. Hand-authored user fonts.conf (without kanso-settings managed marker) is preserved untouched
        let custom_xml = "<?xml version=\"1.0\"?>\n<fontconfig><!-- user custom --></fontconfig>\n";
        fs::write(paths.legacy_fontconfig_xml(), custom_xml).unwrap();
        let actions2 = apply_font_config(&paths, &cfg, false).unwrap();
        assert!(!actions2.iter().any(|a| a.starts_with("[REMOVED]")));
        assert_eq!(
            fs::read_to_string(paths.legacy_fontconfig_xml()).unwrap(),
            custom_xml
        );
    }
}
