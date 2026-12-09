use crate::fs_util::write_or_plan;
use crate::ini::{get_key, remove_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Maximum simultaneous XKB layouts supported reliably by `xkeyboard-config` evdev rules.
pub const MAX_XKB_LAYOUTS: usize = 4;

/// Default modern OS language switching shortcut (Windows 11 / GNOME / Wayfire upstream).
pub const DEFAULT_SWITCH_SHORTCUT_XKB: &str = "grp:win_space_toggle";

pub const WAYFIRE_SWITCH_BINDING_KEY: &str = "always_binding_switch_layout";
pub const WAYFIRE_SWITCH_LEGACY_BINDING_KEY: &str = "binding_switch_layout";
pub const WAYFIRE_SWITCH_COMMAND_KEY: &str = "command_switch_layout";
pub const WAYFIRE_SWITCH_COMMAND_VALUE: &str = "kanso-settings language --next-layout";

pub const LOCALE_HELPER_PATH: &str = "/usr/lib/kanso/kanso-locale-helper";

/// Host glibc UTF-8 locales guaranteed to be pre-generated out of the box for the 4 Regional Format presets.
pub const DEFAULT_REGION_FORMAT_LOCALES: &[&str] =
    &["en_US.UTF-8", "en_GB.UTF-8", "en_SE.UTF-8", "de_DE.UTF-8"];

/// Extra Flatpak runtime language codes configured out of the box alongside default `en`
/// so all 4 Regional Format presets work inside Flatpak sandboxes immediately.
pub const DEFAULT_FLATPAK_EXTRA_LANGUAGES: &[&str] = &["de"];

/// Curated XKB layout-switching shortcut option (`[input] xkb_options = grp:...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XkbSwitchPreset {
    pub option: &'static str,
    pub label: &'static str,
    pub keys: &'static [&'static str],
    pub description: &'static str,
    pub featured: bool,
}

pub const XKB_SWITCH_PRESETS: &[XkbSwitchPreset] = &[
    XkbSwitchPreset {
        option: "grp:win_space_toggle",
        label: "Super + Space",
        keys: &["Super", "Space"],
        description: "Modern standard (Windows / GNOME)",
        featured: true,
    },
    XkbSwitchPreset {
        option: "grp:alt_shift_toggle",
        label: "Alt + Shift",
        keys: &["Alt", "Shift"],
        description: "Classic multi-platform shortcut",
        featured: true,
    },
    XkbSwitchPreset {
        option: "grp:ctrl_shift_toggle",
        label: "Ctrl + Shift",
        keys: &["Ctrl", "Shift"],
        description: "Classic alternative",
        featured: true,
    },
    XkbSwitchPreset {
        option: "grp:ctrl_space_toggle",
        label: "Ctrl + Space",
        keys: &["Ctrl", "Space"],
        description: "macOS / CJK standard",
        featured: true,
    },
    XkbSwitchPreset {
        option: "grp:caps_toggle",
        label: "Caps Lock",
        keys: &["Caps Lock"],
        description: "Single key (Shift+Caps Lock toggles Caps)",
        featured: true,
    },
    XkbSwitchPreset {
        option: "grp:alt_space_toggle",
        label: "Alt + Space",
        keys: &["Alt", "Space"],
        description: "Alt + Spacebar",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:ctrl_alt_toggle",
        label: "Ctrl + Alt",
        keys: &["Ctrl", "Alt"],
        description: "Ctrl + Alt modifiers",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:shifts_toggle",
        label: "Both Shifts",
        keys: &["L Shift", "R Shift"],
        description: "Press Left Shift and Right Shift together",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:alts_toggle",
        label: "Both Alts",
        keys: &["L Alt", "R Alt"],
        description: "Press Left Alt and Right Alt together",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:ctrls_toggle",
        label: "Both Ctrls",
        keys: &["L Ctrl", "R Ctrl"],
        description: "Press Left Ctrl and Right Ctrl together",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:shift_caps_toggle",
        label: "Shift + Caps Lock",
        keys: &["Shift", "Caps Lock"],
        description: "Preserves normal Caps Lock behavior",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:alt_caps_toggle",
        label: "Alt + Caps Lock",
        keys: &["Alt", "Caps Lock"],
        description: "Preserves normal Caps Lock behavior",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:lalt_lshift_toggle",
        label: "Left Alt + Left Shift",
        keys: &["L Alt", "L Shift"],
        description: "Left-side modifiers only",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:ralt_rshift_toggle",
        label: "Right Alt + Right Shift",
        keys: &["R Alt", "R Shift"],
        description: "Right-side modifiers only",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:lctrl_lshift_toggle",
        label: "Left Ctrl + Left Shift",
        keys: &["L Ctrl", "L Shift"],
        description: "Left-side modifiers only",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:rctrl_rshift_toggle",
        label: "Right Ctrl + Right Shift",
        keys: &["R Ctrl", "R Shift"],
        description: "Right-side modifiers only",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:alt_shift_toggle_bidir",
        label: "Alt + Shift (Bidirectional)",
        keys: &["L/R Alt", "Shift"],
        description: "Left switches previous, Right switches next",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:ctrl_shift_toggle_bidir",
        label: "Ctrl + Shift (Bidirectional)",
        keys: &["L/R Ctrl", "Shift"],
        description: "Left switches previous, Right switches next",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:toggle",
        label: "Right Alt (AltGr)",
        keys: &["Right Alt"],
        description: "Single key toggle",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:rctrl_toggle",
        label: "Right Ctrl",
        keys: &["Right Ctrl"],
        description: "Single key toggle",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:menu_toggle",
        label: "Menu Key",
        keys: &["Menu"],
        description: "Dedicated context menu key",
        featured: false,
    },
    XkbSwitchPreset {
        option: "grp:sclk_toggle",
        label: "Scroll Lock",
        keys: &["Scroll Lock"],
        description: "Single key toggle",
        featured: false,
    },
];

pub fn find_xkb_switch_preset(opt: &str) -> Option<&'static XkbSwitchPreset> {
    let trimmed = opt.trim();
    XKB_SWITCH_PRESETS.iter().find(|p| p.option == trimmed)
}

/// Maps XKB modifier-only `grp:*` options to their Wayfire release-only `[command]` activator
/// equivalents so shortcuts like `Ctrl+Shift+T` or `Alt+Shift+Tab` never trigger a layout switch.
pub fn xkb_opt_to_release_binding(opt: &str) -> Option<&'static str> {
    match opt.trim() {
        "grp:ctrl_shift_toggle" => Some("<ctrl> <shift>"),
        "grp:alt_shift_toggle" => Some("<alt> <shift>"),
        "grp:ctrl_alt_toggle" => Some("<ctrl> <alt>"),
        _ => None,
    }
}

/// Reverse-maps a Wayfire modifier-only layout switch binding back to its canonical XKB preset.
pub fn release_binding_to_xkb_opt(binding: &str) -> Option<&'static str> {
    match normalize_wayfire_chord(binding).as_str() {
        "<ctrl> <shift>" => Some("grp:ctrl_shift_toggle"),
        "<alt> <shift>" => Some("grp:alt_shift_toggle"),
        "<ctrl> <alt>" => Some("grp:ctrl_alt_toggle"),
        _ => None,
    }
}

/// Curated Regional Formats presets guaranteed to work consistently across
/// host glibc, Qt/CLDR apps (e.g. Telegram), GTK/browsers, and Flatpak sandboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionFormatPreset {
    #[default]
    Us,
    InternationalUk,
    Iso8601,
    EuropeanDotted,
}

impl RegionFormatPreset {
    pub const ALL: &'static [Self] = &[
        Self::Us,
        Self::InternationalUk,
        Self::Iso8601,
        Self::EuropeanDotted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::InternationalUk => "uk",
            Self::Iso8601 => "iso",
            Self::EuropeanDotted => "eu",
        }
    }

    pub fn locale(self) -> &'static str {
        match self {
            Self::Us => "en_US.UTF-8",
            Self::InternationalUk => "en_GB.UTF-8",
            Self::Iso8601 => "en_SE.UTF-8",
            Self::EuropeanDotted => "de_DE.UTF-8",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Us => "United States (MM/DD/YYYY, 12h)",
            Self::InternationalUk => "International / UK (DD/MM/YYYY, 24h)",
            Self::Iso8601 => "ISO 8601 (YYYY-MM-DD, 24h)",
            Self::EuropeanDotted => "European (DD.MM.YYYY, 24h)",
        }
    }

    /// Parses either a short preset alias (`us`, `uk`, `iso`, `eu`) or a backing locale code.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(preset) = Self::from_locale(trimmed) {
            return Some(preset);
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "us" | "usa" | "united-states" | "mm/dd/yyyy" | "en-us" => Some(Self::Us),
            "uk" | "gb" | "international" | "international-uk" | "dd/mm/yyyy" | "en-gb" => {
                Some(Self::InternationalUk)
            }
            "iso" | "iso8601" | "iso-8601" | "yyyy-mm-dd" | "en-se" | "en-dk" => {
                Some(Self::Iso8601)
            }
            "eu" | "europe" | "european" | "european-dotted" | "dotted" | "dd.mm.yyyy"
            | "de-de" => Some(Self::EuropeanDotted),
            _ => None,
        }
    }

    /// Matches a POSIX locale string to its curated preset (also accepting legacy `en_DK.UTF-8` as ISO 8601).
    pub fn from_locale(code: &str) -> Option<Self> {
        let norm = normalize_locale_key(code);
        match norm.as_str() {
            "en_US.UTF-8" => Some(Self::Us),
            "en_GB.UTF-8" => Some(Self::InternationalUk),
            "en_SE.UTF-8" | "en_DK.UTF-8" => Some(Self::Iso8601),
            "de_DE.UTF-8" => Some(Self::EuropeanDotted),
            _ => None,
        }
    }

    /// Maps an arbitrary display/regional locale to the closest curated preset when unlocking independent formats.
    pub fn for_locale_fallback(code: &str) -> Self {
        if let Some(exact) = Self::from_locale(code) {
            return exact;
        }
        let norm = normalize_locale_key(code);
        let base = strip_locale_codeset(&norm);
        let lang = base.split('_').next().unwrap_or("").to_ascii_lowercase();
        if base.eq_ignore_ascii_case("en_CA")
            || matches!(lang.as_str(), "sv" | "lt" | "hu" | "ja" | "ko" | "zh")
        {
            return Self::Iso8601;
        }
        if matches!(
            lang.as_str(),
            "de" | "ru"
                | "uk"
                | "be"
                | "bg"
                | "cs"
                | "et"
                | "fi"
                | "hr"
                | "is"
                | "lv"
                | "nb"
                | "nn"
                | "no"
                | "pl"
                | "ro"
                | "sk"
                | "sl"
                | "sr"
                | "tr"
        ) {
            return Self::EuropeanDotted;
        }
        Self::InternationalUk
    }
}

/// Optional measurement unit override independent of regional format locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasurementOverride {
    #[default]
    FromRegion,
    Metric,
    Imperial,
}

impl MeasurementOverride {
    pub const ALL: &'static [Self] = &[Self::FromRegion, Self::Metric, Self::Imperial];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FromRegion => "region",
            Self::Metric => "metric",
            Self::Imperial => "imperial",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FromRegion => "Automatic (from Region)",
            Self::Metric => "Metric (km, kg, °C)",
            Self::Imperial => "Imperial / US (mi, lb, °F)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "region" | "auto" | "automatic" | "default" | "from-region" => Some(Self::FromRegion),
            "metric" | "si" | "mm" => Some(Self::Metric),
            "imperial" | "us" => Some(Self::Imperial),
            _ => None,
        }
    }
}

/// Optional paper size override independent of regional format locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PaperOverride {
    #[default]
    FromRegion,
    A4,
    Letter,
}

impl PaperOverride {
    pub const ALL: &'static [Self] = &[Self::FromRegion, Self::A4, Self::Letter];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FromRegion => "region",
            Self::A4 => "a4",
            Self::Letter => "letter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FromRegion => "Automatic (from Region)",
            Self::A4 => "A4 (210 × 297 mm)",
            Self::Letter => "US Letter (8.5 × 11 in)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "region" | "auto" | "automatic" | "default" | "from-region" => Some(Self::FromRegion),
            "a4" | "iso" => Some(Self::A4),
            "letter" | "us-letter" | "us" => Some(Self::Letter),
            _ => None,
        }
    }
}

/// Single keyboard input source (`layout` + optional `variant`, e.g. `us` + `colemak`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardLayoutEntry {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
}

impl KeyboardLayoutEntry {
    pub fn new(layout: impl Into<String>, variant: impl Into<String>) -> Self {
        Self {
            layout: layout.into().trim().to_string(),
            variant: variant.into().trim().to_string(),
        }
    }

    /// Parses compact CLI specs like `"us"`, `"us:colemak"`, or `"ua(phonetic)"`.
    pub fn parse_spec(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let (layout, variant) = if let Some((l, rest)) = s.split_once('(') {
            (l.trim(), rest.trim_end_matches(')').trim())
        } else if let Some((l, v)) = s.split_once(':') {
            (l.trim(), v.trim())
        } else {
            (s, "")
        };
        if !is_valid_xkb_token(layout) || (!variant.is_empty() && !is_valid_xkb_token(variant)) {
            return None;
        }
        Some(Self {
            layout: layout.to_string(),
            variant: variant.to_string(),
        })
    }

    pub fn short_badge(&self) -> String {
        self.layout.to_ascii_uppercase()
    }

    pub fn spec_string(&self) -> String {
        if self.variant.is_empty() {
            self.layout.clone()
        } else {
            format!("{} ({})", self.layout, self.variant)
        }
    }
}

/// Language / keyboard layout switching shortcut stored strictly in `wayfire.ini`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum LayoutSwitchShortcut {
    /// No layout switching shortcut configured.
    #[default]
    None,
    /// Native XKB `grp:*` option in `[input] xkb_options`.
    Xkb(String),
    /// Custom Wayfire `[command] always_binding_switch_layout` activator binding.
    Custom(String),
}

impl LayoutSwitchShortcut {
    /// Parses CLI values like `"none"`, `"super+space"`, `"alt+shift"`, `"grp:caps_toggle"`,
    /// or `"custom:<super> KEY_GRAVE"`.
    pub fn parse_cli(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.is_empty() || lower == "none" || lower == "off" || lower == "disabled" {
            return Some(Self::None);
        }
        if let Some(binding) = trimmed
            .strip_prefix("custom:")
            .or_else(|| trimmed.strip_prefix("CUSTOM:"))
        {
            let b = binding.trim();
            return if b.is_empty() {
                None
            } else {
                Some(Self::Custom(b.to_string()))
            };
        }
        if trimmed.starts_with("grp:") {
            return if is_valid_xkb_option(trimmed) {
                Some(Self::Xkb(trimmed.to_string()))
            } else {
                None
            };
        }
        // Friendly CLI aliases
        let alias = match lower.as_str() {
            "super+space" | "win+space" | "win-space" | "super-space" => "grp:win_space_toggle",
            "alt+shift" | "alt-shift" => "grp:alt_shift_toggle",
            "ctrl+shift" | "ctrl-shift" => "grp:ctrl_shift_toggle",
            "ctrl+alt" | "ctrl-alt" | "alt+ctrl" | "alt-ctrl" => "grp:ctrl_alt_toggle",
            "ctrl+space" | "ctrl-space" => "grp:ctrl_space_toggle",
            "alt+space" | "alt-space" => "grp:alt_space_toggle",
            "caps" | "capslock" | "caps-lock" => "grp:caps_toggle",
            "shift+caps" | "shift+capslock" => "grp:shift_caps_toggle",
            "alt+caps" | "alt+capslock" => "grp:alt_caps_toggle",
            "both-shifts" | "shifts" => "grp:shifts_toggle",
            "both-alts" | "alts" => "grp:alts_toggle",
            "both-ctrls" | "ctrls" => "grp:ctrls_toggle",
            "ralt" | "right-alt" => "grp:toggle",
            "rctrl" | "right-ctrl" => "grp:rctrl_toggle",
            "menu" => "grp:menu_toggle",
            "scroll-lock" | "sclk" => "grp:sclk_toggle",
            _ => {
                // If it looks like a Wayfire binding (contains KEY_ or <mod>), accept as Custom
                if trimmed.contains("KEY_") {
                    return Some(Self::Custom(trimmed.to_string()));
                }
                return None;
            }
        };
        Some(Self::Xkb(alias.to_string()))
    }

    pub fn display_label(&self) -> String {
        match self {
            Self::None => "Disabled (None)".to_string(),
            Self::Xkb(opt) => find_xkb_switch_preset(opt)
                .map(|p| p.label.to_string())
                .unwrap_or_else(|| opt.clone()),
            Self::Custom(binding) => format_wayfire_binding_keycaps(binding).join(" + "),
        }
    }

    pub fn keycaps(&self) -> Vec<String> {
        match self {
            Self::None => vec!["None".to_string()],
            Self::Xkb(opt) => find_xkb_switch_preset(opt)
                .map(|p| p.keys.iter().map(|k| (*k).to_string()).collect())
                .unwrap_or_else(|| vec![opt.clone()]),
            Self::Custom(binding) => format_wayfire_binding_keycaps(binding),
        }
    }

    pub fn summary_value(&self) -> String {
        match self {
            Self::None => "none".to_string(),
            Self::Xkb(opt) => opt.clone(),
            Self::Custom(binding) => format!("custom:{binding}"),
        }
    }

    /// True when this shortcut can be routed through Wayfire's native release-only modifier
    /// activator (`<ctrl> <shift>`, `<alt> <shift>`, `<ctrl> <alt>`) to ignore app combos.
    pub fn supports_release_only(&self) -> bool {
        match self {
            Self::Xkb(opt) => xkb_opt_to_release_binding(opt).is_some(),
            Self::None | Self::Custom(_) => false,
        }
    }

    /// True when this shortcut is an XKB preset containing a regular or dedicated non-modifier
    /// key (e.g. Space, Caps Lock, Menu, Scroll Lock), which does not collide with modifier combos.
    pub fn is_key_based_xkb(&self) -> bool {
        matches!(
            self,
            Self::Xkb(opt)
                if matches!(
                    opt.as_str(),
                    "grp:win_space_toggle"
                        | "grp:ctrl_space_toggle"
                        | "grp:alt_space_toggle"
                        | "grp:caps_toggle"
                        | "grp:shift_caps_toggle"
                        | "grp:alt_caps_toggle"
                        | "grp:menu_toggle"
                        | "grp:sclk_toggle"
                )
        )
    }

    /// Returns the Wayfire release-only activator binding when `switch_on_release` is enabled
    /// and this shortcut has a native Wayfire release-only equivalent.
    pub fn active_release_binding(&self, switch_on_release: bool) -> Option<&'static str> {
        if !switch_on_release {
            return None;
        }
        match self {
            Self::Xkb(opt) => xkb_opt_to_release_binding(opt),
            Self::None | Self::Custom(_) => None,
        }
    }
}

/// Complete Language, Regional Formats, Keyboard Input Sources, and Layout Switching configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageConfig {
    /// Ordered preferred display languages (`preferred_languages[0]` sets `LANG`).
    pub preferred_languages: Vec<String>,
    /// Independent Regional Formats locale (`None` = Same as Display Language).
    pub formats_locale: Option<String>,
    pub measurement_override: MeasurementOverride,
    pub paper_override: PaperOverride,
    /// Ordered XKB keyboard input sources (`1..=MAX_XKB_LAYOUTS`).
    pub keyboard_layouts: Vec<KeyboardLayoutEntry>,
    /// Language switching shortcut (`wayfire.ini` `[input] xkb_options` or `[command]`).
    pub switch_shortcut: LayoutSwitchShortcut,
    /// When true (default), modifier-only shortcuts (`Ctrl+Shift`, `Alt+Shift`, `Ctrl+Alt`)
    /// switch via Wayfire's release-only activator so app shortcuts like `Ctrl+Shift+T`
    /// never accidentally switch keyboard layouts.
    pub switch_on_release: bool,
}

impl Default for LanguageConfig {
    fn default() -> Self {
        Self {
            preferred_languages: vec!["en_US.UTF-8".to_string()],
            formats_locale: None,
            measurement_override: MeasurementOverride::FromRegion,
            paper_override: PaperOverride::FromRegion,
            keyboard_layouts: vec![KeyboardLayoutEntry::new("us", "")],
            switch_shortcut: LayoutSwitchShortcut::None,
            switch_on_release: true,
        }
    }
}

impl LanguageConfig {
    pub fn primary_language(&self) -> &str {
        self.preferred_languages
            .first()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("en_US.UTF-8")
    }

    pub fn effective_formats_locale(&self) -> &str {
        self.formats_locale
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.primary_language())
    }

    /// Formats the GNU gettext `LANGUAGE` fallback chain (e.g. `uk_UA:en_US`), or empty if single.
    pub fn language_fallback_chain(&self) -> String {
        if self.preferred_languages.len() <= 1 {
            return String::new();
        }
        let mut seen = BTreeSet::new();
        let mut parts = Vec::new();
        for loc in &self.preferred_languages {
            let short = strip_locale_codeset(loc);
            if !short.is_empty() && seen.insert(short.to_string()) {
                parts.push(short.to_string());
            }
        }
        parts.join(":")
    }

    pub fn effective_lc_measurement(&self) -> String {
        match self.measurement_override {
            MeasurementOverride::FromRegion => self.effective_formats_locale().to_string(),
            MeasurementOverride::Metric => "C.UTF-8".to_string(),
            MeasurementOverride::Imperial => "en_US.UTF-8".to_string(),
        }
    }

    pub fn effective_lc_paper(&self) -> String {
        match self.paper_override {
            PaperOverride::FromRegion => self.effective_formats_locale().to_string(),
            PaperOverride::A4 => "C.UTF-8".to_string(),
            PaperOverride::Letter => "en_US.UTF-8".to_string(),
        }
    }

    pub fn xkb_layout_string(&self) -> String {
        if self.keyboard_layouts.is_empty() {
            return "us".to_string();
        }
        self.keyboard_layouts
            .iter()
            .take(MAX_XKB_LAYOUTS)
            .map(|e| e.layout.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn xkb_variant_string(&self) -> String {
        let slice: Vec<&KeyboardLayoutEntry> =
            self.keyboard_layouts.iter().take(MAX_XKB_LAYOUTS).collect();
        if slice.iter().all(|e| e.variant.is_empty()) {
            return String::new();
        }
        slice
            .iter()
            .map(|e| e.variant.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Adds a keyboard layout if not already present and under `MAX_XKB_LAYOUTS`.
    /// When transitioning from 1 layout to 2+ layouts with no shortcut set, automatically
    /// enables `Super + Space` (`grp:win_space_toggle`) like modern operating systems.
    pub fn add_keyboard_layout(&mut self, entry: KeyboardLayoutEntry) -> bool {
        if entry.layout.is_empty() || self.keyboard_layouts.len() >= MAX_XKB_LAYOUTS {
            return false;
        }
        if self.keyboard_layouts.contains(&entry) {
            return false;
        }
        let was_single = self.keyboard_layouts.len() == 1;
        self.keyboard_layouts.push(entry);
        if was_single && self.switch_shortcut == LayoutSwitchShortcut::None {
            self.switch_shortcut =
                LayoutSwitchShortcut::Xkb(DEFAULT_SWITCH_SHORTCUT_XKB.to_string());
        }
        true
    }

    pub fn remove_keyboard_layout(&mut self, index: usize) -> bool {
        if self.keyboard_layouts.len() <= 1 || index >= self.keyboard_layouts.len() {
            return false;
        }
        self.keyboard_layouts.remove(index);
        true
    }

    pub fn move_keyboard_layout(&mut self, from: usize, to: usize) -> bool {
        if from >= self.keyboard_layouts.len() || to >= self.keyboard_layouts.len() || from == to {
            return false;
        }
        let item = self.keyboard_layouts.remove(from);
        self.keyboard_layouts.insert(to, item);
        true
    }

    pub fn add_preferred_language(&mut self, locale: String) -> bool {
        let trimmed = locale.trim().to_string();
        if trimmed.is_empty() || self.preferred_languages.iter().any(|l| l == &trimmed) {
            return false;
        }
        self.preferred_languages.push(trimmed);
        true
    }

    pub fn remove_preferred_language(&mut self, index: usize) -> bool {
        if self.preferred_languages.len() <= 1 || index >= self.preferred_languages.len() {
            return false;
        }
        self.preferred_languages.remove(index);
        true
    }

    pub fn move_preferred_language(&mut self, from: usize, to: usize) -> bool {
        if from >= self.preferred_languages.len()
            || to >= self.preferred_languages.len()
            || from == to
        {
            return false;
        }
        let item = self.preferred_languages.remove(from);
        self.preferred_languages.insert(to, item);
        true
    }

    /// Returns deduplicated locale codes required by this config that are not yet compiled
    /// in the system's generated locales set (ignoring `C.UTF-8` / `C` / `POSIX`).
    pub fn missing_generated_locales(&self, generated: &BTreeSet<String>) -> Vec<String> {
        let mut needed = Vec::new();
        for loc in [
            self.primary_language(),
            self.effective_formats_locale(),
            &self.effective_lc_measurement(),
            &self.effective_lc_paper(),
        ] {
            let trimmed = loc.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("C.UTF-8")
                || trimmed.eq_ignore_ascii_case("C")
                || trimmed.eq_ignore_ascii_case("POSIX")
            {
                continue;
            }
            if !is_locale_in_generated_set(trimmed, generated)
                && !needed.iter().any(|x| x == trimmed)
            {
                needed.push(trimmed.to_string());
            }
        }
        needed
    }

    /// Returns all locale environment variables written to `locale.conf` and `65-kanso-locale.conf`.
    pub fn locale_env_pairs(&self) -> Vec<(String, String)> {
        let lang = self.primary_language().to_string();
        let fmt = self.effective_formats_locale().to_string();
        let meas = self.effective_lc_measurement();
        let paper = self.effective_lc_paper();
        let fallback = self.language_fallback_chain();

        let mut pairs = vec![("LANG".to_string(), lang)];
        if !fallback.is_empty() {
            pairs.push(("LANGUAGE".to_string(), fallback));
        }
        pairs.push(("LC_ADDRESS".to_string(), fmt.clone()));
        pairs.push(("LC_IDENTIFICATION".to_string(), fmt.clone()));
        pairs.push(("LC_MEASUREMENT".to_string(), meas));
        pairs.push(("LC_MONETARY".to_string(), fmt.clone()));
        pairs.push(("LC_NAME".to_string(), fmt.clone()));
        pairs.push(("LC_NUMERIC".to_string(), fmt.clone()));
        pairs.push(("LC_PAPER".to_string(), paper));
        pairs.push(("LC_TELEPHONE".to_string(), fmt.clone()));
        pairs.push(("LC_TIME".to_string(), fmt));
        pairs
    }
}

pub fn strip_locale_codeset(locale: &str) -> &str {
    let before_dot = locale.split('.').next().unwrap_or(locale);
    before_dot.split('@').next().unwrap_or(before_dot).trim()
}

pub fn normalize_locale_key(locale: &str) -> String {
    let trimmed = locale.trim();
    if let Some((base, rest)) = trimmed.split_once('.') {
        let (codeset, modifier) = match rest.split_once('@') {
            Some((c, m)) => (c, Some(m)),
            None => (rest, None),
        };
        let norm_cs =
            if codeset.eq_ignore_ascii_case("utf8") || codeset.eq_ignore_ascii_case("utf-8") {
                "UTF-8".to_string()
            } else {
                codeset.to_ascii_uppercase()
            };
        match modifier {
            Some(m) => format!("{base}.{norm_cs}@{m}"),
            None => format!("{base}.{norm_cs}"),
        }
    } else {
        trimmed.to_string()
    }
}

pub fn is_locale_in_generated_set(locale: &str, generated: &BTreeSet<String>) -> bool {
    let norm = normalize_locale_key(locale);
    generated.iter().any(|g| normalize_locale_key(g) == norm)
}

pub fn is_valid_xkb_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_valid_xkb_option(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b':')
}

pub fn is_valid_locale_token(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || b == b'_'
                || b == b'-'
                || b == b'.'
                || b == b'@'
                || b == b'+'
        })
}

/// Parses comma-separated `xkb_layout` and `xkb_variant` strings from `wayfire.ini`
/// into paired `KeyboardLayoutEntry` entries.
pub fn parse_xkb_layouts(layout_raw: &str, variant_raw: &str) -> Vec<KeyboardLayoutEntry> {
    let layouts: Vec<&str> = layout_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if layouts.is_empty() {
        return vec![KeyboardLayoutEntry::new("us", "")];
    }
    let variants: Vec<&str> = if variant_raw.trim().is_empty() {
        Vec::new()
    } else {
        variant_raw.split(',').map(str::trim).collect()
    };

    let mut out = Vec::new();
    for (idx, lay) in layouts.into_iter().take(MAX_XKB_LAYOUTS).enumerate() {
        let var = variants.get(idx).copied().unwrap_or("");
        let entry = KeyboardLayoutEntry::new(lay, var);
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    if out.is_empty() {
        out.push(KeyboardLayoutEntry::new("us", ""));
    }
    out
}

/// Extracts the active `grp:*` option from a comma-separated `xkb_options` string, if any.
pub fn extract_xkb_grp_option(xkb_options: &str) -> Option<String> {
    xkb_options
        .split(',')
        .map(str::trim)
        .find(|tok| tok.starts_with("grp:") && !tok.is_empty())
        .map(ToString::to_string)
}

/// Replaces all `grp:*` tokens in `existing` with `grp_opt` (or strips them if `None`),
/// preserving every non-`grp:` XKB option in its original order.
pub fn merge_xkb_options(existing: &str, grp_opt: Option<&str>) -> String {
    let mut kept: Vec<String> = existing
        .split(',')
        .map(str::trim)
        .filter(|tok| !tok.is_empty() && !tok.starts_with("grp:"))
        .map(ToString::to_string)
        .collect();
    if let Some(opt) = grp_opt.map(str::trim).filter(|s| !s.is_empty()) {
        kept.push(opt.to_string());
    }
    kept.join(",")
}

/// Normalizes a single Wayfire keybinding chord (e.g. `<shift> <super> KEY_S`)
/// to canonical lowercase modifier order + uppercase key for conflict comparison.
pub fn normalize_wayfire_chord(chord: &str) -> String {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut super_mod = false;
    let mut rest = Vec::new();

    for tok in chord.split_whitespace() {
        match tok.to_ascii_lowercase().as_str() {
            "<ctrl>" => ctrl = true,
            "<alt>" => alt = true,
            "<shift>" => shift = true,
            "<super>" => super_mod = true,
            _ => rest.push(tok.to_ascii_uppercase()),
        }
    }

    let mut parts = Vec::new();
    if ctrl {
        parts.push("<ctrl>".to_string());
    }
    if alt {
        parts.push("<alt>".to_string());
    }
    if shift {
        parts.push("<shift>".to_string());
    }
    if super_mod {
        parts.push("<super>".to_string());
    }
    parts.extend(rest);
    parts.join(" ")
}

/// Scans `wayfire.ini` for any existing keybinding matching `candidate_binding`
/// (excluding `command/always_binding_switch_layout` and `command/binding_switch_layout`).
pub fn find_wayfire_binding_conflict(wayfire_ini: &str, candidate_binding: &str) -> Option<String> {
    let target = normalize_wayfire_chord(candidate_binding);
    if target.is_empty() {
        return None;
    }

    let mut section = String::new();
    for line in wayfire_ini.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            section = trimmed[1..trimmed.len() - 1].trim().to_string();
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let Some((raw_k, raw_v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = raw_k.trim();
        if section == "command"
            && (key == WAYFIRE_SWITCH_BINDING_KEY || key == WAYFIRE_SWITCH_LEGACY_BINDING_KEY)
        {
            continue;
        }
        let val = raw_v.trim();
        if !val.contains("KEY_") && !val.contains('<') {
            continue;
        }
        for alt_chord in val.split('|') {
            if normalize_wayfire_chord(alt_chord) == target {
                return Some(format!("{section}/{key}"));
            }
        }
    }
    None
}

/// Maps a Linux evdev keycode (`gdk_hw_keycode - 8`) to a Wayfire `KEY_*` name.
pub fn evdev_keycode_to_wayfire_key(evdev: u16) -> Option<&'static str> {
    Some(match evdev {
        2 => "KEY_1",
        3 => "KEY_2",
        4 => "KEY_3",
        5 => "KEY_4",
        6 => "KEY_5",
        7 => "KEY_6",
        8 => "KEY_7",
        9 => "KEY_8",
        10 => "KEY_9",
        11 => "KEY_0",
        12 => "KEY_MINUS",
        13 => "KEY_EQUAL",
        15 => "KEY_TAB",
        16 => "KEY_Q",
        17 => "KEY_W",
        18 => "KEY_E",
        19 => "KEY_R",
        20 => "KEY_T",
        21 => "KEY_Y",
        22 => "KEY_U",
        23 => "KEY_I",
        24 => "KEY_O",
        25 => "KEY_P",
        26 => "KEY_LEFTBRACE",
        27 => "KEY_RIGHTBRACE",
        28 => "KEY_ENTER",
        30 => "KEY_A",
        31 => "KEY_S",
        32 => "KEY_D",
        33 => "KEY_F",
        34 => "KEY_G",
        35 => "KEY_H",
        36 => "KEY_J",
        37 => "KEY_K",
        38 => "KEY_L",
        39 => "KEY_SEMICOLON",
        40 => "KEY_APOSTROPHE",
        41 => "KEY_GRAVE",
        43 => "KEY_BACKSLASH",
        44 => "KEY_Z",
        45 => "KEY_X",
        46 => "KEY_C",
        47 => "KEY_V",
        48 => "KEY_B",
        49 => "KEY_N",
        50 => "KEY_M",
        51 => "KEY_COMMA",
        52 => "KEY_DOT",
        53 => "KEY_SLASH",
        57 => "KEY_SPACE",
        58 => "KEY_CAPSLOCK",
        59 => "KEY_F1",
        60 => "KEY_F2",
        61 => "KEY_F3",
        62 => "KEY_F4",
        63 => "KEY_F5",
        64 => "KEY_F6",
        65 => "KEY_F7",
        66 => "KEY_F8",
        67 => "KEY_F9",
        68 => "KEY_F10",
        70 => "KEY_SCROLLLOCK",
        87 => "KEY_F11",
        88 => "KEY_F12",
        99 => "KEY_SYSRQ",
        102 => "KEY_HOME",
        103 => "KEY_UP",
        104 => "KEY_PAGEUP",
        105 => "KEY_LEFT",
        106 => "KEY_RIGHT",
        107 => "KEY_END",
        108 => "KEY_DOWN",
        109 => "KEY_PAGEDOWN",
        110 => "KEY_INSERT",
        111 => "KEY_DELETE",
        119 => "KEY_PAUSE",
        127 | 139 => "KEY_COMPOSE",
        183 => "KEY_F13",
        184 => "KEY_F14",
        185 => "KEY_F15",
        186 => "KEY_F16",
        187 => "KEY_F17",
        188 => "KEY_F18",
        189 => "KEY_F19",
        190 => "KEY_F20",
        _ => return None,
    })
}

/// Formats modifiers + Wayfire `KEY_*` name into a canonical Wayfire activator string.
pub fn format_wayfire_binding(
    ctrl: bool,
    alt: bool,
    shift: bool,
    super_mod: bool,
    key_name: &str,
) -> String {
    let mut parts = Vec::new();
    if ctrl {
        parts.push("<ctrl>");
    }
    if alt {
        parts.push("<alt>");
    }
    if shift {
        parts.push("<shift>");
    }
    if super_mod {
        parts.push("<super>");
    }
    parts.push(key_name.trim());
    parts.join(" ")
}

/// Formats a Wayfire binding (e.g. `<super> <shift> KEY_GRAVE`) as human-readable keycaps.
pub fn format_wayfire_binding_keycaps(binding: &str) -> Vec<String> {
    let mut caps = Vec::new();
    for tok in binding.split_whitespace() {
        let cap = match tok.to_ascii_lowercase().as_str() {
            "<ctrl>" => "Ctrl".to_string(),
            "<alt>" => "Alt".to_string(),
            "<shift>" => "Shift".to_string(),
            "<super>" => "Super".to_string(),
            _ => match tok.to_ascii_uppercase().as_str() {
                "KEY_SPACE" => "Space".to_string(),
                "KEY_TAB" => "Tab".to_string(),
                "KEY_GRAVE" => "` / ~".to_string(),
                "KEY_MINUS" => "-".to_string(),
                "KEY_EQUAL" => "=".to_string(),
                "KEY_LEFTBRACE" => "[".to_string(),
                "KEY_RIGHTBRACE" => "]".to_string(),
                "KEY_BACKSLASH" => "\\".to_string(),
                "KEY_SEMICOLON" => ";".to_string(),
                "KEY_APOSTROPHE" => "'".to_string(),
                "KEY_COMMA" => ",".to_string(),
                "KEY_DOT" => ".".to_string(),
                "KEY_SLASH" => "/".to_string(),
                "KEY_CAPSLOCK" => "Caps Lock".to_string(),
                "KEY_SCROLLLOCK" => "Scroll Lock".to_string(),
                "KEY_COMPOSE" => "Menu".to_string(),
                "KEY_ENTER" => "Enter".to_string(),
                "KEY_PAGEUP" => "PgUp".to_string(),
                "KEY_PAGEDOWN" => "PgDn".to_string(),
                "KEY_SYSRQ" | "KEY_PRINT" => "PrtSc".to_string(),
                other => other.strip_prefix("KEY_").unwrap_or(other).to_string(),
            },
        };
        caps.push(cap);
    }
    caps
}

// ── XKB Layout & Variant Catalog Discovery ───────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XkbVariantInfo {
    pub name: String,
    pub description: String,
    pub short_description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XkbLayoutInfo {
    pub name: String,
    pub description: String,
    pub short_description: String,
    pub variants: Vec<XkbVariantInfo>,
}

#[derive(Debug, Clone, Default)]
pub struct XkbCatalog {
    pub layouts: Vec<XkbLayoutInfo>,
}

impl XkbCatalog {
    pub fn find_layout(&self, layout: &str) -> Option<&XkbLayoutInfo> {
        self.layouts.iter().find(|l| l.name == layout)
    }

    pub fn describe_entry(&self, entry: &KeyboardLayoutEntry) -> (String, String, String) {
        let badge = entry.short_badge();
        let Some(lay) = self.find_layout(&entry.layout) else {
            return (badge, entry.layout.clone(), entry.spec_string());
        };
        if entry.variant.is_empty() {
            (badge, lay.description.clone(), entry.layout.clone())
        } else {
            let var_desc = lay
                .variants
                .iter()
                .find(|v| v.name == entry.variant)
                .map(|v| v.description.as_str())
                .unwrap_or(&entry.variant);
            let title = if var_desc
                .to_ascii_lowercase()
                .starts_with(&lay.description.to_ascii_lowercase())
            {
                var_desc.to_string()
            } else {
                format!("{} — {}", lay.description, var_desc)
            };
            (badge, title, entry.spec_string())
        }
    }
}

pub fn discover_xkb_catalog(paths: &KansoPaths) -> XkbCatalog {
    if let Ok(xml) = fs::read_to_string(paths.xkb_evdev_xml()) {
        let layouts = parse_evdev_xml_layouts(&xml);
        if !layouts.is_empty() {
            return XkbCatalog { layouts };
        }
    }
    if let Ok(lst) = fs::read_to_string(paths.xkb_evdev_lst()) {
        let layouts = parse_evdev_lst_layouts(&lst);
        if !layouts.is_empty() {
            return XkbCatalog { layouts };
        }
    }
    curated_fallback_xkb_catalog()
}

pub fn curated_fallback_xkb_catalog() -> XkbCatalog {
    type FallbackEntry<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);
    let entries: &[FallbackEntry<'_>] = &[
        (
            "us",
            "English (US)",
            "en",
            &[
                ("intl", "English (US, intl., with dead keys)"),
                ("altgr-intl", "English (intl., with AltGr dead keys)"),
                ("dvorak", "English (Dvorak)"),
                ("colemak", "English (Colemak)"),
                ("mac", "English (Macintosh)"),
            ],
        ),
        (
            "gb",
            "English (UK)",
            "en",
            &[("mac", "English (UK, Macintosh)")],
        ),
        (
            "de",
            "German",
            "de",
            &[
                ("nodeadkeys", "German (no dead keys)"),
                ("mac", "German (Macintosh)"),
            ],
        ),
        (
            "fr",
            "French",
            "fr",
            &[("azerty", "French (AZERTY)"), ("bepo", "French (BÉPO)")],
        ),
        (
            "es",
            "Spanish",
            "es",
            &[("nodeadkeys", "Spanish (no dead keys)")],
        ),
        ("it", "Italian", "it", &[]),
        ("pt", "Portuguese", "pt", &[]),
        ("br", "Portuguese (Brazil)", "pt", &[]),
        ("pl", "Polish", "pl", &[]),
        (
            "ua",
            "Ukrainian",
            "uk",
            &[
                ("phonetic", "Ukrainian (phonetic)"),
                ("winkeys", "Ukrainian (Windows)"),
            ],
        ),
        ("ru", "Russian", "ru", &[("phonetic", "Russian (phonetic)")]),
        ("jp", "Japanese", "ja", &[]),
        ("kr", "Korean", "ko", &[]),
        ("cn", "Chinese", "zh", &[]),
        ("nl", "Dutch", "nl", &[]),
        ("se", "Swedish", "sv", &[]),
        ("no", "Norwegian", "no", &[]),
        ("fi", "Finnish", "fi", &[]),
        ("dk", "Danish", "da", &[]),
        ("cz", "Czech", "cs", &[("qwerty", "Czech (QWERTY)")]),
        ("tr", "Turkish", "tr", &[("f", "Turkish (F)")]),
        ("gr", "Greek", "el", &[]),
        ("il", "Hebrew", "he", &[]),
        ("ara", "Arabic", "ar", &[]),
    ];

    let layouts = entries
        .iter()
        .map(|(name, desc, short, vars)| XkbLayoutInfo {
            name: (*name).to_string(),
            description: (*desc).to_string(),
            short_description: (*short).to_string(),
            variants: vars
                .iter()
                .map(|(vn, vd)| XkbVariantInfo {
                    name: (*vn).to_string(),
                    description: (*vd).to_string(),
                    short_description: String::new(),
                })
                .collect(),
        })
        .collect();
    XkbCatalog { layouts }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(unescape_xml(block[start..end].trim()))
}

pub fn parse_evdev_xml_layouts(xml: &str) -> Vec<XkbLayoutInfo> {
    let Some(list_start) = xml.find("<layoutList>") else {
        return Vec::new();
    };
    let rest = &xml[list_start..];
    let Some(list_end) = rest.find("</layoutList>") else {
        return Vec::new();
    };
    let mut cursor = &rest[..list_end];
    let mut layouts = Vec::new();

    while let Some(lay_start) = cursor.find("<layout>") {
        let after = &cursor[lay_start + "<layout>".len()..];
        let Some(lay_end) = after.find("</layout>") else {
            break;
        };
        let block = &after[..lay_end];
        cursor = &after[lay_end + "</layout>".len()..];

        // Primary layout configItem appears before <variantList>
        let head = match block.find("<variantList>") {
            Some(vpos) => &block[..vpos],
            None => block,
        };
        let Some(name) = extract_xml_tag(head, "name") else {
            continue;
        };
        let description = extract_xml_tag(head, "description").unwrap_or_else(|| name.clone());
        let short_description =
            extract_xml_tag(head, "shortDescription").unwrap_or_else(|| name.clone());

        let mut variants = Vec::new();
        if let Some(vstart) = block.find("<variantList>") {
            let mut vcur = &block[vstart..];
            while let Some(vs) = vcur.find("<variant>") {
                let vafter = &vcur[vs + "<variant>".len()..];
                let Some(ve) = vafter.find("</variant>") else {
                    break;
                };
                let vblock = &vafter[..ve];
                vcur = &vafter[ve + "</variant>".len()..];
                if let Some(vname) = extract_xml_tag(vblock, "name") {
                    let vdesc =
                        extract_xml_tag(vblock, "description").unwrap_or_else(|| vname.clone());
                    let vshort = extract_xml_tag(vblock, "shortDescription").unwrap_or_default();
                    variants.push(XkbVariantInfo {
                        name: vname,
                        description: vdesc,
                        short_description: vshort,
                    });
                }
            }
        }
        variants.sort_by(|a, b| a.description.cmp(&b.description));

        layouts.push(XkbLayoutInfo {
            name,
            description,
            short_description,
            variants,
        });
    }

    layouts.sort_by(|a, b| a.description.cmp(&b.description));
    layouts
}

fn parse_evdev_lst_layouts(lst: &str) -> Vec<XkbLayoutInfo> {
    let mut section = "";
    let mut map: BTreeMap<String, XkbLayoutInfo> = BTreeMap::new();

    for line in lst.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sec) = trimmed.strip_prefix('!') {
            section = sec.trim();
            continue;
        }
        match section {
            "layout" => {
                let mut parts = trimmed.splitn(2, char::is_whitespace);
                let Some(code) = parts.next() else { continue };
                let desc = parts.next().map(str::trim).unwrap_or(code);
                map.insert(
                    code.to_string(),
                    XkbLayoutInfo {
                        name: code.to_string(),
                        description: desc.to_string(),
                        short_description: code.to_string(),
                        variants: Vec::new(),
                    },
                );
            }
            "variant" => {
                let mut parts = trimmed.splitn(2, char::is_whitespace);
                let Some(vcode) = parts.next() else { continue };
                let rest = parts.next().map(str::trim).unwrap_or("");
                let Some((lcode, vdesc)) = rest.split_once(':') else {
                    continue;
                };
                let lcode = lcode.trim();
                let vdesc = vdesc.trim();
                if let Some(lay) = map.get_mut(lcode) {
                    lay.variants.push(XkbVariantInfo {
                        name: vcode.to_string(),
                        description: vdesc.to_string(),
                        short_description: String::new(),
                    });
                }
            }
            _ => {}
        }
    }

    let mut layouts: Vec<XkbLayoutInfo> = map.into_values().collect();
    for l in &mut layouts {
        l.variants.sort_by(|a, b| a.description.cmp(&b.description));
    }
    layouts.sort_by(|a, b| a.description.cmp(&b.description));
    layouts
}

/// Helper checking whether `needle` appears at a word boundary in `haystack`.
fn contains_word_prefix(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    for (idx, _) in haystack.match_indices(needle) {
        if idx == 0 {
            return true;
        }
        if let Some(prev) = haystack[..idx].chars().next_back() {
            if !prev.is_alphanumeric() {
                return true;
            }
        }
    }
    false
}

/// Computes a relevance ranking key `(tier, tie_breaker)` for searching XKB keyboard layouts
/// and variants. Lower `tier` values sort higher. Returns `None` when the entry does not match.
///
/// Ranking order for non-empty queries:
/// - Tier 0: Base layout exact match on description or XKB layout code (e.g. `"Russian"`, `"ru"`).
/// - Tier 1: Base layout whose description starts with the query (or exact short code).
/// - Tier 2: Base layout matching the query at a word boundary (e.g. `"us"` in `"English (US)"`).
/// - Tier 3: Base layout matching anywhere as a substring.
/// - Tier 4: Variant exact match on variant code or full variant description (e.g. `"colemak"`).
/// - Tier 5: Variant whose code starts with the query (e.g. `"colemak_dh"`).
/// - Tier 6: Variant belonging to a layout whose own name/code matches (e.g. `Russian (phonetic)`).
/// - Tier 7: Cross-layout variant whose description starts with or word-matches the query.
/// - Tier 8: Substring match in variant description/code.
pub fn score_xkb_search_match(
    query: &str,
    layout_code: &str,
    layout_short: &str,
    layout_desc: &str,
    variant_code: &str,
    variant_desc: &str,
) -> Option<(u8, String)> {
    let q = query.trim().to_ascii_lowercase();
    let is_base = variant_code.trim().is_empty();
    let l_code = layout_code.trim().to_ascii_lowercase();
    let l_short = layout_short.trim().to_ascii_lowercase();
    let l_desc = layout_desc.trim().to_ascii_lowercase();

    if q.is_empty() {
        return if is_base { Some((0, l_desc)) } else { None };
    }

    if is_base {
        if l_desc == q || l_code == q {
            return Some((0, l_desc));
        }
        if l_desc.starts_with(&q) || l_short == q {
            return Some((1, l_desc));
        }
        if contains_word_prefix(&l_desc, &q) {
            return Some((2, l_desc));
        }
        if l_desc.contains(&q) || l_code.contains(&q) || l_short.contains(&q) {
            return Some((3, l_desc));
        }
        return None;
    }

    let v_code = variant_code.trim().to_ascii_lowercase();
    let v_desc = variant_desc.trim().to_ascii_lowercase();
    let tie = format!("{v_desc} ({l_desc})");

    if v_code == q || v_desc == q {
        return Some((4, tie));
    }
    if v_code.starts_with(&q) {
        return Some((5, tie));
    }
    if l_desc == q || l_code == q || l_desc.starts_with(&q) {
        return Some((6, tie));
    }
    if v_desc.starts_with(&q) {
        return Some((7, tie));
    }
    if contains_word_prefix(&v_desc, &q) {
        return Some((8, tie));
    }
    if v_desc.contains(&q) || v_code.contains(&q) || l_desc.contains(&q) || l_code.contains(&q) {
        return Some((9, tie));
    }
    None
}

/// Computes a relevance ranking key `(tier, tie_breaker)` for searching glibc locales.
/// Prioritizes exact language/code matches and canonical primary territories (e.g. `ru_RU`
/// before `ru_UA` when searching `"Russian"`).
pub fn score_locale_search_match(query: &str, info: &LocaleInfo) -> Option<(u8, String)> {
    let q = query.trim().to_ascii_lowercase();
    let disp = info.display_name.to_ascii_lowercase();
    if q.is_empty() {
        return Some((0, disp));
    }

    let native = info.native_name.to_ascii_lowercase();
    let code = info.code.to_ascii_lowercase();
    let short = strip_locale_codeset(&code);
    let mut parts = short.split('_');
    let lang_part = parts.next().unwrap_or("");
    let terr_part = parts.next().unwrap_or("");

    let is_canonical = !lang_part.is_empty()
        && (lang_part == terr_part
            || matches!(
                short,
                "en_us"
                    | "en_gb"
                    | "ja_jp"
                    | "ko_kr"
                    | "zh_cn"
                    | "uk_ua"
                    | "sv_se"
                    | "da_dk"
                    | "cs_cz"
                    | "el_gr"
                    | "he_il"
                    | "hi_in"
                    | "vi_vn"
                    | "nb_no"
                    | "sl_si"
                    | "sr_rs"
                    | "be_by"
                    | "ka_ge"
                    | "hy_am"
                    | "kk_kz"
            ));

    if code == q || short == q || disp == q || native == q || lang_part == q {
        return Some((if is_canonical { 0 } else { 1 }, disp));
    }
    if disp.starts_with(&q) || native.starts_with(&q) {
        return Some((if is_canonical { 2 } else { 3 }, disp));
    }
    if contains_word_prefix(&disp, &q) || contains_word_prefix(&native, &q) {
        return Some((4, disp));
    }
    if disp.contains(&q) || native.contains(&q) || code.contains(&q) {
        return Some((5, disp));
    }
    None
}

// ── System Locale Discovery & Regional Format Previews ───────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleInfo {
    /// Full locale identifier (e.g. `en_US.UTF-8`, `uk_UA.UTF-8`, `de_DE.UTF-8`).
    pub code: String,
    /// Human-readable English display name (e.g. `English (United States)`).
    pub display_name: String,
    /// Native endonym (e.g. `Deutsch`, `Українська`, `日本語`), or empty if identical/unknown.
    pub native_name: String,
    /// Whether this locale is already compiled in `/usr/lib/locale/locale-archive`.
    pub is_generated: bool,
}

impl LocaleInfo {
    pub fn picker_label(&self) -> String {
        if !self.native_name.is_empty()
            && !self
                .display_name
                .to_ascii_lowercase()
                .starts_with(&self.native_name.to_ascii_lowercase())
        {
            format!("{} — {}", self.display_name, self.native_name)
        } else {
            self.display_name.clone()
        }
    }

    pub fn search_haystack(&self) -> String {
        format!(
            "{} {} {}",
            self.display_name.to_ascii_lowercase(),
            self.native_name.to_ascii_lowercase(),
            self.code.to_ascii_lowercase()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatPreview {
    pub locale_code: String,
    pub date_long: String,
    pub date_short: String,
    pub time_sample: String,
    pub number_sample: String,
    pub currency_sample: String,
    pub measurement_label: String,
    pub paper_label: String,
    pub first_weekday_label: String,
}

pub fn discover_generated_locales(paths: &KansoPaths) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    set.insert("C.UTF-8".to_string());

    if paths.sys_root == Path::new("/") {
        if let Ok(out) = Command::new("localectl").arg("list-locales").output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let t = line.trim();
                    if !t.is_empty() {
                        set.insert(normalize_locale_key(t));
                    }
                }
            }
        }
    }

    if let Ok(gen_text) = fs::read_to_string(paths.system_locale_gen()) {
        for line in gen_text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(code) = trimmed.split_whitespace().next() {
                if is_valid_locale_token(code) {
                    set.insert(normalize_locale_key(code));
                }
            }
        }
    }

    set
}

pub fn curated_fallback_locales(generated: &BTreeSet<String>) -> Vec<LocaleInfo> {
    let raw: &[(&str, &str, &str)] = &[
        ("en_US.UTF-8", "English (United States)", "English"),
        ("en_GB.UTF-8", "English (United Kingdom)", "English"),
        ("en_CA.UTF-8", "English (Canada)", "English"),
        ("en_AU.UTF-8", "English (Australia)", "English"),
        ("de_DE.UTF-8", "German (Germany)", "Deutsch"),
        ("fr_FR.UTF-8", "French (France)", "Français"),
        ("es_ES.UTF-8", "Spanish (Spain)", "Español"),
        ("es_MX.UTF-8", "Spanish (Mexico)", "Español"),
        ("it_IT.UTF-8", "Italian (Italy)", "Italiano"),
        ("pt_BR.UTF-8", "Portuguese (Brazil)", "Português"),
        ("pt_PT.UTF-8", "Portuguese (Portugal)", "Português"),
        ("nl_NL.UTF-8", "Dutch (Netherlands)", "Nederlands"),
        ("pl_PL.UTF-8", "Polish (Poland)", "Polski"),
        ("uk_UA.UTF-8", "Ukrainian (Ukraine)", "Українська"),
        ("ru_RU.UTF-8", "Russian (Russia)", "Русский"),
        ("ja_JP.UTF-8", "Japanese (Japan)", "日本語"),
        ("ko_KR.UTF-8", "Korean (South Korea)", "한국어"),
        ("zh_CN.UTF-8", "Chinese (China)", "中文"),
        ("zh_TW.UTF-8", "Chinese (Taiwan)", "繁體中文"),
        ("sv_SE.UTF-8", "Swedish (Sweden)", "Svenska"),
        ("nb_NO.UTF-8", "Norwegian Bokmål (Norway)", "Norsk bokmål"),
        ("da_DK.UTF-8", "Danish (Denmark)", "Dansk"),
        ("fi_FI.UTF-8", "Finnish (Finland)", "Suomi"),
        ("cs_CZ.UTF-8", "Czech (Czechia)", "Čeština"),
        ("tr_TR.UTF-8", "Turkish (Turkey)", "Türkçe"),
        ("ar_EG.UTF-8", "Arabic (Egypt)", "العربية"),
        ("he_IL.UTF-8", "Hebrew (Israel)", "עברית"),
        ("hi_IN.UTF-8", "Hindi (India)", "हिन्दी"),
    ];

    raw.iter()
        .map(|(code, eng, native)| LocaleInfo {
            code: (*code).to_string(),
            display_name: (*eng).to_string(),
            native_name: (*native).to_string(),
            is_generated: is_locale_in_generated_set(code, generated),
        })
        .collect()
}

pub fn discover_locales(paths: &KansoPaths) -> Vec<LocaleInfo> {
    let generated = discover_generated_locales(paths);
    let Ok(supported) = fs::read_to_string(paths.i18n_supported()) else {
        return curated_fallback_locales(&generated);
    };

    let mut codes = Vec::new();
    let mut seen = BTreeSet::new();
    for line in supported.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(code) = parts.next() else { continue };
        let charset = parts.next().unwrap_or("");
        if !charset.eq_ignore_ascii_case("UTF-8") {
            continue;
        }
        if seen.insert(code.to_string()) {
            codes.push(code.to_string());
        }
    }

    if codes.is_empty() {
        return curated_fallback_locales(&generated);
    }

    let locales_dir = paths.i18n_locales_dir();
    let mut out = Vec::with_capacity(codes.len());
    for code in codes {
        let base_file = locale_source_filename(&code);
        let parsed = fs::read_to_string(locales_dir.join(&base_file))
            .ok()
            .map(|text| parse_glibc_locale_identity(&text));

        let (display_name, native_name) = match parsed {
            Some((lang, terr, native)) => {
                let display = format_locale_display_name(&code, &lang, &terr);
                (display, capitalize_first(&native))
            }
            None => (code.clone(), String::new()),
        };

        out.push(LocaleInfo {
            is_generated: is_locale_in_generated_set(&code, &generated),
            code,
            display_name,
            native_name,
        });
    }

    out.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.code.cmp(&b.code))
    });
    out
}

fn locale_source_filename(code: &str) -> String {
    // e.g. `en_US.UTF-8` -> `en_US`, `sr_RS.UTF-8@latin` -> `sr_RS@latin`, `be_BY@latin` -> `be_BY@latin`
    if let Some((before_dot, after_dot)) = code.split_once('.') {
        if let Some((_, modifier)) = after_dot.split_once('@') {
            format!("{before_dot}@{modifier}")
        } else {
            before_dot.to_string()
        }
    } else {
        code.to_string()
    }
}

fn capitalize_first(s: &str) -> String {
    let trimmed = s.trim();
    let mut chars = trimmed.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn format_locale_display_name(code: &str, language: &str, territory: &str) -> String {
    let lang = language.trim();
    let terr = territory.trim();
    let modifier = code.split_once('@').map(|(_, m)| m.trim());

    let mut base = if lang.is_empty() {
        code.to_string()
    } else if terr.is_empty() {
        lang.to_string()
    } else {
        // Normalize verbose glibc names like "American English" + "United States"
        let clean_lang = match lang {
            "American English" => "English",
            "British English" => "English",
            "Australian English" => "English",
            "Canadian English" => "English",
            other => other,
        };
        format!("{clean_lang} ({terr})")
    };

    if let Some(m) = modifier.filter(|m| !m.is_empty()) {
        base.push_str(&format!(" [{m}]"));
    }
    base
}

fn decode_glibc_string(raw: &str, escape_char: char) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == escape_char && i + 1 < chars.len() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if chars[i] == '<' && i + 2 < chars.len() && chars[i + 1] == 'U' {
            if let Some(close_rel) = chars[i + 2..].iter().position(|&c| c == '>') {
                let hex: String = chars[i + 2..i + 2 + close_rel].iter().collect();
                if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(cp) {
                        out.push(ch);
                        i = i + 2 + close_rel + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn parse_quoted_value(rest: &str, escape_char: char) -> Option<String> {
    let start = rest.find('"')? + 1;
    let slice = &rest[start..];
    let mut raw = String::new();
    let mut chars = slice.chars().peekable();
    while let Some(c) = chars.next() {
        if c == escape_char {
            if let Some(next) = chars.next() {
                raw.push(c);
                raw.push(next);
            }
        } else if c == '"' {
            return Some(decode_glibc_string(&raw, escape_char));
        } else {
            raw.push(c);
        }
    }
    None
}

fn parse_glibc_locale_identity(text: &str) -> (String, String, String) {
    let mut escape_char = '/';
    let mut language = String::new();
    let mut territory = String::new();
    let mut lang_name = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('%') || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("escape_char") {
            if let Some(ch) = rest.trim().chars().next() {
                escape_char = ch;
            }
            continue;
        }
        if language.is_empty() {
            if let Some(rest) = trimmed.strip_prefix("language") {
                if rest.starts_with(char::is_whitespace) {
                    if let Some(v) = parse_quoted_value(rest, escape_char) {
                        language = v;
                    }
                }
            }
        }
        if territory.is_empty() {
            if let Some(rest) = trimmed.strip_prefix("territory") {
                if rest.starts_with(char::is_whitespace) {
                    if let Some(v) = parse_quoted_value(rest, escape_char) {
                        territory = v;
                    }
                }
            }
        }
        if lang_name.is_empty() {
            if let Some(rest) = trimmed.strip_prefix("lang_name") {
                if rest.starts_with(char::is_whitespace) {
                    if let Some(v) = parse_quoted_value(rest, escape_char) {
                        lang_name = v;
                    }
                }
            }
        }
    }

    (language, territory, lang_name)
}

#[derive(Debug, Default)]
struct RawLocaleSection {
    copy_from: Option<String>,
    strings: BTreeMap<String, String>,
    string_lists: BTreeMap<String, Vec<String>>,
    ints: BTreeMap<String, i32>,
}

fn parse_glibc_section(text: &str, section_name: &str) -> RawLocaleSection {
    let mut escape_char = '/';
    let mut in_section = false;
    let end_marker = format!("END {section_name}");
    let mut raw_lines: Vec<String> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('%') || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("escape_char") {
            if let Some(ch) = rest.trim().chars().next() {
                escape_char = ch;
            }
            continue;
        }
        if trimmed == section_name {
            in_section = true;
            continue;
        }
        if in_section && trimmed == end_marker {
            break;
        }
        if in_section {
            // Join backslash/escape_char line continuations
            if let Some(prev) = raw_lines.last_mut() {
                if prev.ends_with(escape_char)
                    && !prev.ends_with(&format!("{escape_char}{escape_char}"))
                {
                    prev.pop();
                    prev.push_str(trimmed);
                    continue;
                }
            }
            raw_lines.push(trimmed.to_string());
        }
    }

    let mut sec = RawLocaleSection::default();
    for line in raw_lines {
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(key) = parts.next() else { continue };
        let rest = parts.next().map(str::trim).unwrap_or("");
        if key == "copy" {
            if let Some(target) = parse_quoted_value(rest, escape_char) {
                sec.copy_from = Some(target);
            }
            continue;
        }
        if rest.contains(';') && rest.contains('"') {
            let mut items = Vec::new();
            let mut rem = rest;
            while let Some(qstart) = rem.find('"') {
                let after_open = &rem[qstart + 1..];
                let mut buf = String::new();
                let mut consumed = 0usize;
                let mut iter = after_open.char_indices().peekable();
                while let Some((idx, c)) = iter.next() {
                    if c == escape_char {
                        if let Some((_, next)) = iter.next() {
                            buf.push(c);
                            buf.push(next);
                        }
                    } else if c == '"' {
                        consumed = idx + 1;
                        break;
                    } else {
                        buf.push(c);
                    }
                }
                items.push(decode_glibc_string(&buf, escape_char));
                if consumed == 0 || consumed >= after_open.len() {
                    break;
                }
                rem = &after_open[consumed..];
            }
            if !items.is_empty() {
                sec.string_lists.insert(key.to_string(), items);
            }
        } else if rest.starts_with('"') {
            if let Some(val) = parse_quoted_value(rest, escape_char) {
                sec.strings.insert(key.to_string(), val);
            }
        } else if let Some(first_tok) = rest.split_whitespace().next() {
            if let Ok(num) = first_tok.parse::<i32>() {
                sec.ints.insert(key.to_string(), num);
            }
        }
    }

    sec
}

fn load_resolved_section(
    locales_dir: &Path,
    locale_file: &str,
    section_name: &str,
    depth: u8,
) -> RawLocaleSection {
    if depth > 4 {
        return RawLocaleSection::default();
    }
    let Ok(text) = fs::read_to_string(locales_dir.join(locale_file)) else {
        return RawLocaleSection::default();
    };
    let sec = parse_glibc_section(&text, section_name);
    if let Some(ref parent) = sec.copy_from {
        if parent != locale_file {
            let mut inherited = load_resolved_section(locales_dir, parent, section_name, depth + 1);
            inherited.strings.extend(sec.strings);
            inherited.string_lists.extend(sec.string_lists);
            inherited.ints.extend(sec.ints);
            return inherited;
        }
    }
    sec
}

/// Formats a glibc strftime pattern for fixed reference Sunday, Dec 6, 2026 at 15:48:00.
fn format_sample_strftime(
    fmt: &str,
    weekday_full: &str,
    weekday_abbr: &str,
    month_full: &str,
    month_abbr: &str,
    pm_marker: &str,
) -> String {
    let mut out = String::new();
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' && i + 1 < chars.len() {
            let mut next_idx = i + 1;
            // Skip optional GNU/POSIX flags (`-`, `_`, `0`, `E`, `O`)
            while next_idx < chars.len() && matches!(chars[next_idx], '-' | '_' | '0' | 'E' | 'O') {
                next_idx += 1;
            }
            if next_idx < chars.len() {
                match chars[next_idx] {
                    'Y' => out.push_str("2026"),
                    'y' => out.push_str("26"),
                    'm' => out.push_str("12"),
                    'd' => out.push_str("06"),
                    'e' => out.push('6'),
                    'A' => out.push_str(weekday_full),
                    'a' => out.push_str(weekday_abbr),
                    'B' | 'h' => out.push_str(month_full),
                    'b' => out.push_str(month_abbr),
                    'H' | 'k' => out.push_str("15"),
                    'I' | 'l' => out.push('3'),
                    'M' => out.push_str("48"),
                    'S' => out.push_str("00"),
                    'p' | 'P' => out.push_str(if pm_marker.is_empty() {
                        "PM"
                    } else {
                        pm_marker
                    }),
                    'T' | 'X' => out.push_str("15:48"),
                    'R' => out.push_str("15:48"),
                    'r' => {
                        let p = if pm_marker.is_empty() {
                            "PM"
                        } else {
                            pm_marker
                        };
                        out.push_str(&format!("3:48 {p}"));
                    }
                    '%' => out.push('%'),
                    _ => {}
                }
                i = next_idx + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    // Strip trailing seconds `:00` for cleaner modern OS time display
    out.replace(":00 ", " ")
        .trim_end_matches(":00")
        .trim()
        .to_string()
}

/// Computes live regional format samples (Date, Time, Numbers, Currency, Measurement, Paper,
/// First Day of Week) directly from `/usr/share/i18n/locales/<locale>` even if uncompiled.
pub fn compute_format_preview(
    paths: &KansoPaths,
    locale_code: &str,
    measurement_override: MeasurementOverride,
    paper_override: PaperOverride,
) -> FormatPreview {
    let locales_dir = paths.i18n_locales_dir();
    let base = locale_source_filename(locale_code);

    let num_sec = load_resolved_section(&locales_dir, &base, "LC_NUMERIC", 0);
    let mon_sec = load_resolved_section(&locales_dir, &base, "LC_MONETARY", 0);
    let time_sec = load_resolved_section(&locales_dir, &base, "LC_TIME", 0);
    let meas_sec = load_resolved_section(&locales_dir, &base, "LC_MEASUREMENT", 0);
    let paper_sec = load_resolved_section(&locales_dir, &base, "LC_PAPER", 0);

    let dec = num_sec
        .strings
        .get("decimal_point")
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or(".");
    let thou = num_sec
        .strings
        .get("thousands_sep")
        .map(String::as_str)
        .unwrap_or(",");
    let number_sample = format!("1{thou}234{thou}567{dec}89");

    let curr_sym = mon_sec
        .strings
        .get("currency_symbol")
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or("$");
    let m_dec = mon_sec
        .strings
        .get("mon_decimal_point")
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or(dec);
    let m_thou = mon_sec
        .strings
        .get("mon_thousands_sep")
        .map(String::as_str)
        .unwrap_or(thou);
    let frac = mon_sec.ints.get("frac_digits").copied().unwrap_or(2);
    let precedes = mon_sec.ints.get("p_cs_precedes").copied().unwrap_or(1) == 1;
    let sep_space = mon_sec.ints.get("p_sep_by_space").copied().unwrap_or(0) != 0;
    let amount = if frac == 0 {
        format!("1{m_thou}235")
    } else {
        format!("1{m_thou}234{m_dec}50")
    };
    let sp = if sep_space { " " } else { "" };
    let currency_sample = if precedes {
        format!("{curr_sym}{sp}{amount}")
    } else {
        format!("{amount}{sp}{curr_sym}")
    };

    let weekday_full = time_sec
        .string_lists
        .get("day")
        .and_then(|v| v.first())
        .map(String::as_str)
        .unwrap_or("Sunday");
    let weekday_abbr = time_sec
        .string_lists
        .get("abday")
        .and_then(|v| v.first())
        .map(String::as_str)
        .unwrap_or("Sun");
    let month_full = time_sec
        .string_lists
        .get("mon")
        .and_then(|v| v.get(11))
        .map(String::as_str)
        .unwrap_or("December");
    let month_abbr = time_sec
        .string_lists
        .get("abmon")
        .and_then(|v| v.get(11))
        .map(String::as_str)
        .unwrap_or("Dec");
    let pm_marker = time_sec
        .string_lists
        .get("am_pm")
        .and_then(|v| v.get(1))
        .map(String::as_str)
        .unwrap_or("PM");

    let d_fmt = time_sec
        .strings
        .get("d_fmt")
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or("%m/%d/%Y");
    let date_short = format_sample_strftime(
        d_fmt,
        weekday_full,
        weekday_abbr,
        month_full,
        month_abbr,
        pm_marker,
    );

    let date_long = if d_fmt.contains('年') {
        format!("2026年12月6日 ({weekday_full})")
    } else if d_fmt.starts_with("%m") {
        format!("{weekday_full}, {month_full} 6, 2026")
    } else {
        format!("{weekday_full}, 6 {month_full} 2026")
    };

    let t_fmt = time_sec
        .strings
        .get("t_fmt")
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or("%r");
    let time_sample = format_sample_strftime(
        t_fmt,
        weekday_full,
        weekday_abbr,
        month_full,
        month_abbr,
        pm_marker,
    );

    let region_is_imperial = meas_sec.ints.get("measurement").copied().unwrap_or(1) == 2;
    let is_imperial = match measurement_override {
        MeasurementOverride::FromRegion => region_is_imperial,
        MeasurementOverride::Metric => false,
        MeasurementOverride::Imperial => true,
    };
    let measurement_label = if is_imperial {
        "Imperial / US (mi, lb, °F)".to_string()
    } else {
        "Metric (km, kg, °C)".to_string()
    };

    let region_is_letter = paper_sec.ints.get("height").copied().unwrap_or(297) == 279;
    let is_letter = match paper_override {
        PaperOverride::FromRegion => region_is_letter,
        PaperOverride::A4 => false,
        PaperOverride::Letter => true,
    };
    let paper_label = if is_letter {
        "US Letter (8.5 × 11 in)".to_string()
    } else {
        "A4 (210 × 297 mm)".to_string()
    };

    let first_weekday_label = match time_sec.ints.get("first_weekday").copied().unwrap_or(1) {
        2 => "Monday".to_string(),
        7 => "Saturday".to_string(),
        _ => "Sunday".to_string(),
    };

    FormatPreview {
        locale_code: locale_code.to_string(),
        date_long,
        date_short,
        time_sample,
        number_sample,
        currency_sample,
        measurement_label,
        paper_label,
        first_weekday_label,
    }
}

// ── Wayfire Live Keyboard State IPC ──────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayfireKeyboardState {
    pub possible_layouts: Vec<String>,
    pub layout: String,
    pub layout_index: usize,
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

fn wayfire_ipc_request(payload: &Value) -> io::Result<Value> {
    let sock = discover_wayfire_socket()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Wayfire IPC socket not found"))?;
    let mut stream = UnixStream::connect(&sock)?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));

    let body =
        serde_json::to_vec(payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len_bytes = (body.len() as u32).to_le_bytes();
    stream.write_all(&len_bytes)?;
    stream.write_all(&body)?;
    stream.flush()?;

    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let resp_len = u32::from_le_bytes(hdr) as usize;
    if resp_len == 0 || resp_len > 256 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Wayfire IPC response size",
        ));
    }
    let mut buf = vec![0u8; resp_len];
    stream.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Queries live active keyboard layout and layout names from Wayfire IPC.
pub fn query_wayfire_keyboard_state() -> Option<WayfireKeyboardState> {
    let resp = wayfire_ipc_request(&json!({"method": "wayfire/get-keyboard-state"})).ok()?;
    let layout_index = resp.get("layout-index")?.as_u64()? as usize;
    let layout = resp
        .get("layout")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let possible_layouts = resp
        .get("possible-layouts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(WayfireKeyboardState {
        possible_layouts,
        layout,
        layout_index,
    })
}

/// Immediately switches the active Wayfire keyboard layout to `index` via IPC.
pub fn set_wayfire_keyboard_layout(index: usize) -> io::Result<()> {
    let resp = wayfire_ipc_request(&json!({
        "method": "wayfire/set-keyboard-state",
        "data": { "layout-index": index }
    }))?;
    if resp.get("result").and_then(Value::as_str) == Some("ok") {
        Ok(())
    } else {
        let err = resp
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("wayfire/set-keyboard-state failed");
        Err(io::Error::other(err))
    }
}

/// Cycles the live Wayfire keyboard layout forward (`delta = 1`) or backward (`delta = -1`).
pub fn cycle_wayfire_keyboard_layout(delta: i32) -> io::Result<WayfireKeyboardState> {
    let state = query_wayfire_keyboard_state().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Wayfire keyboard state unavailable",
        )
    })?;
    let total = state.possible_layouts.len();
    if total <= 1 {
        return Ok(state);
    }
    let next = ((state.layout_index as i64) + (delta as i64)).rem_euclid(total as i64) as usize;
    set_wayfire_keyboard_layout(next)?;
    Ok(
        query_wayfire_keyboard_state().unwrap_or(WayfireKeyboardState {
            layout: state
                .possible_layouts
                .get(next)
                .cloned()
                .unwrap_or_default(),
            layout_index: next,
            possible_layouts: state.possible_layouts,
        }),
    )
}

// ── Load & Apply Persistence ─────────────────────────────────────────────────

fn parse_env_kv_file(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_string();
            let val = v
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_string();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

/// Loads `LanguageConfig` from `~/.config/kanso/language.ini`, `~/.config/environment.d/65-kanso-locale.conf`,
/// `~/.config/locale.conf`, `/etc/locale.conf`, and `~/.config/wayfire.ini`.
pub fn load_language_config(paths: &KansoPaths) -> LanguageConfig {
    let mut cfg = LanguageConfig::default();

    // 1. Seed display & regional locale from system -> user locale.conf -> user environment.d
    let mut env_vars = BTreeMap::new();
    for p in [
        paths.system_locale_conf(),
        paths.user_locale_conf(),
        paths.locale_env_conf(),
    ] {
        if let Ok(text) = fs::read_to_string(p) {
            env_vars.extend(parse_env_kv_file(&text));
        }
    }

    if let Some(lang) = env_vars.get("LANG") {
        cfg.preferred_languages = vec![normalize_locale_key(lang)];
    }
    if let Some(chain) = env_vars.get("LANGUAGE") {
        let mut list = Vec::new();
        for tok in chain.split(':').map(str::trim).filter(|s| !s.is_empty()) {
            let full = if tok.contains('.') || tok == "C" || tok == "POSIX" {
                normalize_locale_key(tok)
            } else {
                format!("{tok}.UTF-8")
            };
            if !list.contains(&full) {
                list.push(full);
            }
        }
        if !list.is_empty() {
            cfg.preferred_languages = list;
        }
    }

    if let Some(lc_time) = env_vars.get("LC_TIME") {
        let norm_time = normalize_locale_key(lc_time);
        if norm_time != cfg.primary_language() {
            cfg.formats_locale = Some(norm_time);
        }
    }

    // 2. Overlay structured UI metadata from ~/.config/kanso/language.ini when present
    if let Ok(ini) = fs::read_to_string(paths.language_ini()) {
        if let Some(langs) = get_key(&ini, "Language", "preferred") {
            let parsed: Vec<String> = langs
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(normalize_locale_key)
                .collect();
            if !parsed.is_empty() {
                cfg.preferred_languages = parsed;
            }
        }
        if let Some(same) = get_key(&ini, "Formats", "same_as_display") {
            if same.eq_ignore_ascii_case("true") {
                cfg.formats_locale = None;
            } else if let Some(loc) = get_key(&ini, "Formats", "locale") {
                let t = loc.trim();
                if !t.is_empty() {
                    cfg.formats_locale = Some(normalize_locale_key(t));
                }
            }
        }
        if let Some(m) =
            get_key(&ini, "Formats", "measurement").and_then(|s| MeasurementOverride::parse(&s))
        {
            cfg.measurement_override = m;
        }
        if let Some(p) = get_key(&ini, "Formats", "paper").and_then(|s| PaperOverride::parse(&s)) {
            cfg.paper_override = p;
        }
        if let Some(rel) = get_key(&ini, "Shortcut", "switch_on_release") {
            match rel.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => cfg.switch_on_release = true,
                "false" | "0" | "no" => cfg.switch_on_release = false,
                _ => {}
            }
        }
    }

    // 3. Load keyboard layouts & switching shortcut strictly from ~/.config/wayfire.ini
    if let Ok(wf) = fs::read_to_string(paths.wayfire_ini()) {
        let lay_raw = get_key(&wf, "input", "xkb_layout").unwrap_or_else(|| "us".to_string());
        let var_raw = get_key(&wf, "input", "xkb_variant").unwrap_or_default();
        cfg.keyboard_layouts = parse_xkb_layouts(&lay_raw, &var_raw);

        let custom_binding = get_key(&wf, "command", WAYFIRE_SWITCH_BINDING_KEY)
            .or_else(|| get_key(&wf, "command", WAYFIRE_SWITCH_LEGACY_BINDING_KEY))
            .filter(|s| !s.trim().is_empty());
        let xkb_opts = get_key(&wf, "input", "xkb_options").unwrap_or_default();
        let grp_opt = extract_xkb_grp_option(&xkb_opts);

        cfg.switch_shortcut = if let Some(opt) = grp_opt {
            if xkb_opt_to_release_binding(&opt).is_some() {
                cfg.switch_on_release = false;
            }
            LayoutSwitchShortcut::Xkb(opt)
        } else if let Some(binding) = custom_binding {
            if let Some(mapped_xkb) = release_binding_to_xkb_opt(&binding) {
                cfg.switch_on_release = true;
                LayoutSwitchShortcut::Xkb(mapped_xkb.to_string())
            } else {
                LayoutSwitchShortcut::Custom(binding)
            }
        } else {
            LayoutSwitchShortcut::None
        };
    }

    cfg
}

pub fn render_language_ini(cfg: &LanguageConfig) -> String {
    let same_as_display = cfg.formats_locale.is_none();
    let formats_val = cfg.formats_locale.as_deref().unwrap_or("");
    format!(
        "# Kanso OS — Language & Region preferences (managed by kanso-settings)\n\
[Language]\n\
preferred={}\n\
\n\
[Formats]\n\
same_as_display={}\n\
locale={}\n\
measurement={}\n\
paper={}\n\
\n\
[Shortcut]\n\
switch_on_release={}\n",
        cfg.preferred_languages.join(","),
        same_as_display,
        formats_val,
        cfg.measurement_override.as_str(),
        cfg.paper_override.as_str(),
        cfg.switch_on_release
    )
}

pub fn render_locale_env_file(cfg: &LanguageConfig, header_comment: &str) -> String {
    let mut out = String::new();
    out.push_str(header_comment);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    for (k, v) in cfg.locale_env_pairs() {
        out.push_str(&format!("{k}={v}\n"));
    }
    out
}

/// Applies `LanguageConfig` atomically:
/// 1. Keyboard layouts (`xkb_layout`, `xkb_variant`) & switching shortcut (`xkb_options` / `[command]`)
///    in `~/.config/wayfire.ini` (live-reloaded immediately by Wayfire).
/// 2. User locale files (`~/.config/locale.conf`, `~/.config/environment.d/65-kanso-locale.conf`,
///    `~/.config/kanso/language.ini`).
/// 3. Live `systemd --user` & D-Bus activation environment update so newly launched apps
///    inherit the updated display language and regional formats right away.
pub fn apply_language_config(
    paths: &KansoPaths,
    cfg: &LanguageConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();

    // 1. Update ~/.config/wayfire.ini ([input] + optional [command] switch binding)
    let wf_path = paths.wayfire_ini();
    let existing_wf = fs::read_to_string(&wf_path).unwrap_or_default();
    let existing_xkb_opts = get_key(&existing_wf, "input", "xkb_options").unwrap_or_default();

    let (grp_opt, command_binding): (Option<&str>, Option<String>) = if let Some(rel_binding) = cfg
        .switch_shortcut
        .active_release_binding(cfg.switch_on_release)
    {
        (None, Some(rel_binding.to_string()))
    } else {
        match &cfg.switch_shortcut {
            LayoutSwitchShortcut::Xkb(opt) => (Some(opt.as_str()), None),
            LayoutSwitchShortcut::Custom(binding) if !binding.trim().is_empty() => {
                (None, Some(binding.trim().to_string()))
            }
            LayoutSwitchShortcut::None | LayoutSwitchShortcut::Custom(_) => (None, None),
        }
    };
    let merged_xkb_opts = merge_xkb_options(&existing_xkb_opts, grp_opt);

    let input_map = BTreeMap::from([
        ("xkb_layout".to_string(), cfg.xkb_layout_string()),
        ("xkb_variant".to_string(), cfg.xkb_variant_string()),
        ("xkb_options".to_string(), merged_xkb_opts),
    ]);

    let mut updates = BTreeMap::from([("input".to_string(), input_map)]);
    let mut updated_wf = if let Some(binding) = command_binding {
        updates.insert(
            "command".to_string(),
            BTreeMap::from([
                (WAYFIRE_SWITCH_BINDING_KEY.to_string(), binding),
                (
                    WAYFIRE_SWITCH_COMMAND_KEY.to_string(),
                    WAYFIRE_SWITCH_COMMAND_VALUE.to_string(),
                ),
            ]),
        );
        let cleaned = remove_key(&existing_wf, "command", WAYFIRE_SWITCH_LEGACY_BINDING_KEY);
        update_sections(&cleaned, &updates, true)
    } else {
        let mut cleaned = update_sections(&existing_wf, &updates, true);
        cleaned = remove_key(&cleaned, "command", WAYFIRE_SWITCH_BINDING_KEY);
        cleaned = remove_key(&cleaned, "command", WAYFIRE_SWITCH_LEGACY_BINDING_KEY);
        cleaned = remove_key(&cleaned, "command", WAYFIRE_SWITCH_COMMAND_KEY);
        cleaned
    };
    if !updated_wf.ends_with('\n') {
        updated_wf.push('\n');
    }
    actions.push(write_or_plan(&wf_path, &updated_wf, dry_run)?);

    // 2. Write ~/.config/locale.conf & ~/.config/environment.d/65-kanso-locale.conf
    let locale_conf_body = render_locale_env_file(
        cfg,
        "# Kanso OS — User Display Language & Regional Formats (managed by kanso-settings)",
    );
    actions.push(write_or_plan(
        &paths.user_locale_conf(),
        &locale_conf_body,
        dry_run,
    )?);

    let env_d_body = render_locale_env_file(
        cfg,
        "# Kanso OS — User locale environment (managed by kanso-settings)\n\
# Loaded by systemd-environment-d-generator, kanso-session, and /etc/profile.d/50-kanso-session.sh.",
    );
    let env_action = write_or_plan(&paths.locale_env_conf(), &env_d_body, dry_run)?;
    let env_changed = env_action.starts_with("[UPDATED]");
    actions.push(env_action);

    // 3. Write structured preferences to ~/.config/kanso/language.ini
    let ini_body = render_language_ini(cfg);
    actions.push(write_or_plan(&paths.language_ini(), &ini_body, dry_run)?);

    // 4. Propagate locale env to systemd user manager, D-Bus activation, and shell launchers
    //    so newly launched apps (including pinned taskbar / Flatpak apps) inherit updated LC_* immediately.
    let env_pairs = cfg.locale_env_pairs();
    let set_args: Vec<String> = env_pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec systemctl --user set-environment {}",
            set_args.join(" ")
        ));
        actions.push("[DRY-RUN] restart kanso-sfwbar, kanso-launcher".to_string());
    } else if paths.is_live_home() && env_changed {
        let mut sys_cmd = Command::new("systemctl");
        sys_cmd.args(["--user", "set-environment"]);
        for arg in &set_args {
            sys_cmd.arg(arg);
        }
        let _ = sys_cmd.status();
        if cfg.language_fallback_chain().is_empty() {
            let _ = Command::new("systemctl")
                .args(["--user", "unset-environment", "LANGUAGE"])
                .status();
        }
        let mut dbus_cmd = Command::new("dbus-update-activation-environment");
        dbus_cmd.arg("--systemd");
        for arg in &set_args {
            dbus_cmd.arg(arg);
        }
        let _ = dbus_cmd.status();

        if crate::taskbar::restart_sfwbar().is_ok() {
            actions.push("[RESTARTED] kanso-sfwbar.service".to_string());
        }
        let launcher_active = Command::new("systemctl")
            .args(["--user", "is-active", "--quiet", "kanso-launcher.service"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if launcher_active
            && Command::new("systemctl")
                .args(["--user", "restart", "--no-block", "kanso-launcher.service"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        {
            actions.push("[RESTARTED] kanso-launcher.service".to_string());
        }
    }

    Ok(actions)
}

// ── Privileged System Operations via Polkit (`pkexec`) ───────────────────────

pub fn build_generate_locales_args(locales: &[String]) -> io::Result<Vec<String>> {
    let mut args = vec![LOCALE_HELPER_PATH.to_string(), "generate".to_string()];
    let mut count = 0usize;
    for loc in locales {
        let norm = normalize_locale_key(loc);
        if !is_valid_locale_token(&norm) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid locale identifier: '{loc}'"),
            ));
        }
        args.push(norm);
        count += 1;
    }
    if count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no locales provided to generate",
        ));
    }
    Ok(args)
}

pub fn build_apply_system_args(cfg: &LanguageConfig) -> io::Result<Vec<String>> {
    let mut args = vec![LOCALE_HELPER_PATH.to_string(), "apply-system".to_string()];

    for (k, v) in cfg.locale_env_pairs() {
        if k == "LANGUAGE" {
            continue;
        }
        if !is_valid_locale_token(&v) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid locale value for {k}: '{v}'"),
            ));
        }
        args.push(format!("--locale={k}={v}"));
    }

    let xkb_layout = cfg.xkb_layout_string();
    let xkb_variant = cfg.xkb_variant_string();
    let xkb_options = match &cfg.switch_shortcut {
        LayoutSwitchShortcut::Xkb(opt) => opt.clone(),
        _ => String::new(),
    };
    args.push(format!("--xkb-layout={xkb_layout}"));
    args.push(format!("--xkb-variant={xkb_variant}"));
    args.push(format!("--xkb-options={xkb_options}"));
    Ok(args)
}

pub fn run_pkexec_generate_locales(locales: &[String]) -> io::Result<String> {
    let args = build_generate_locales_args(locales)?;
    run_pkexec_helper(&args)
}

pub fn run_pkexec_apply_system_wide(cfg: &LanguageConfig) -> io::Result<String> {
    let args = build_apply_system_args(cfg)?;
    run_pkexec_helper(&args)
}

fn run_pkexec_helper(args: &[String]) -> io::Result<String> {
    if !Path::new(LOCALE_HELPER_PATH).is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("system helper not found at {LOCALE_HELPER_PATH}"),
        ));
    }
    let output = Command::new("pkexec").args(args).output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let code = output.status.code().unwrap_or(1);
        if code == 126 || code == 127 {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Authentication cancelled or polkit unavailable.",
            ))
        } else if stderr.is_empty() {
            Err(io::Error::other(format!(
                "System locale helper exited with status {code}."
            )))
        } else {
            Err(io::Error::other(stderr))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn merges_xkb_options_while_preserving_unrelated_options() {
        assert_eq!(
            merge_xkb_options(
                "caps:escape,grp:alt_shift_toggle,compose:ralt",
                Some("grp:win_space_toggle")
            ),
            "caps:escape,compose:ralt,grp:win_space_toggle"
        );
        assert_eq!(
            merge_xkb_options("caps:escape,grp:alt_shift_toggle", None),
            "caps:escape"
        );
        assert_eq!(
            merge_xkb_options("", Some("grp:ctrl_shift_toggle")),
            "grp:ctrl_shift_toggle"
        );
        assert_eq!(
            extract_xkb_grp_option("caps:escape, grp:win_space_toggle , compose:ralt").as_deref(),
            Some("grp:win_space_toggle")
        );
        assert_eq!(extract_xkb_grp_option("caps:escape"), None);
    }

    #[test]
    fn positional_xkb_layout_and_variant_roundtrip() {
        let mut cfg = LanguageConfig::default();
        assert_eq!(cfg.xkb_layout_string(), "us");
        assert_eq!(cfg.xkb_variant_string(), "");
        assert_eq!(cfg.switch_shortcut, LayoutSwitchShortcut::None);

        // Adding 2nd layout auto-enables modern Super+Space shortcut when none was set
        assert!(cfg.add_keyboard_layout(KeyboardLayoutEntry::new("ua", "phonetic")));
        assert_eq!(cfg.xkb_layout_string(), "us,ua");
        assert_eq!(cfg.xkb_variant_string(), ",phonetic");
        assert_eq!(
            cfg.switch_shortcut,
            LayoutSwitchShortcut::Xkb(DEFAULT_SWITCH_SHORTCUT_XKB.to_string())
        );

        // Duplicate rejected
        assert!(!cfg.add_keyboard_layout(KeyboardLayoutEntry::new("ua", "phonetic")));

        // Up to 4 layouts allowed; 5th rejected
        assert!(cfg.add_keyboard_layout(KeyboardLayoutEntry::new("de", "")));
        assert!(cfg.add_keyboard_layout(KeyboardLayoutEntry::new("fr", "azerty")));
        assert!(!cfg.add_keyboard_layout(KeyboardLayoutEntry::new("es", "")));
        assert_eq!(cfg.xkb_layout_string(), "us,ua,de,fr");
        assert_eq!(cfg.xkb_variant_string(), ",phonetic,,azerty");

        // Parse back identically
        let parsed = parse_xkb_layouts(&cfg.xkb_layout_string(), &cfg.xkb_variant_string());
        assert_eq!(parsed, cfg.keyboard_layouts);

        // Cannot remove final remaining layout
        assert!(cfg.remove_keyboard_layout(3));
        assert!(cfg.remove_keyboard_layout(2));
        assert!(cfg.remove_keyboard_layout(1));
        assert!(!cfg.remove_keyboard_layout(0));
    }

    #[test]
    fn language_apply_dry_run_and_roundtrip_both_xkb_and_custom_shortcut() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[input]\nxkb_layout = us\nxkb_options = caps:escape\nkb_repeat_delay = 300\n\n[command]\nbinding_lock = <super> KEY_L\ncommand_lock = kanso-lock\n",
        )
        .unwrap();

        let mut cfg = load_language_config(&paths);
        assert_eq!(cfg.primary_language(), "en_US.UTF-8");
        assert_eq!(cfg.keyboard_layouts.len(), 1);
        assert_eq!(cfg.switch_shortcut, LayoutSwitchShortcut::None);
        assert!(cfg.switch_on_release);

        cfg.preferred_languages = vec!["uk_UA.UTF-8".to_string(), "en_US.UTF-8".to_string()];
        cfg.formats_locale = Some("de_DE.UTF-8".to_string());
        cfg.measurement_override = MeasurementOverride::Metric;
        cfg.paper_override = PaperOverride::A4;
        cfg.add_keyboard_layout(KeyboardLayoutEntry::new("ua", "phonetic"));
        cfg.switch_shortcut = LayoutSwitchShortcut::Xkb("grp:win_space_toggle".to_string());

        let dry = apply_language_config(&paths, &cfg, true).unwrap();
        assert!(dry.iter().all(|l| l.starts_with("[DRY-RUN]")));
        assert!(!paths.user_locale_conf().exists());

        apply_language_config(&paths, &cfg, false).unwrap();
        let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(wf.contains("xkb_layout = us,ua"));
        assert!(wf.contains("xkb_variant = ,phonetic"));
        assert!(wf.contains("xkb_options = caps:escape,grp:win_space_toggle"));
        assert!(wf.contains("kb_repeat_delay = 300"));
        assert!(!wf.contains(WAYFIRE_SWITCH_BINDING_KEY));

        let env_d = fs::read_to_string(paths.locale_env_conf()).unwrap();
        assert!(env_d.contains("LANG=uk_UA.UTF-8"));
        assert!(env_d.contains("LANGUAGE=uk_UA:en_US"));
        assert!(env_d.contains("LC_TIME=de_DE.UTF-8"));
        assert!(env_d.contains("LC_MEASUREMENT=C.UTF-8"));
        assert!(env_d.contains("LC_PAPER=C.UTF-8"));

        let reloaded = load_language_config(&paths);
        assert_eq!(reloaded, cfg);

        // Switch to Custom Wayfire shortcut -> clears grp:* while preserving caps:escape
        cfg.switch_shortcut = LayoutSwitchShortcut::Custom("<super> KEY_GRAVE".to_string());
        apply_language_config(&paths, &cfg, false).unwrap();
        let wf_custom = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(wf_custom.contains("xkb_options = caps:escape\n"));
        assert!(wf_custom.contains("always_binding_switch_layout = <super> KEY_GRAVE"));
        assert!(wf_custom.contains("command_switch_layout = kanso-settings language --next-layout"));
        assert_eq!(load_language_config(&paths), cfg);

        // Disable shortcut -> removes custom binding cleanly
        cfg.switch_shortcut = LayoutSwitchShortcut::None;
        apply_language_config(&paths, &cfg, false).unwrap();
        let wf_none = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(!wf_none.contains(WAYFIRE_SWITCH_BINDING_KEY));
        assert!(!wf_none.contains(WAYFIRE_SWITCH_COMMAND_KEY));
        assert_eq!(load_language_config(&paths), cfg);
    }

    #[test]
    fn switch_on_release_routes_modifier_shortcuts_and_roundtrips() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[input]\nxkb_layout = us,ru\nxkb_options = caps:escape,grp:ctrl_shift_toggle\n",
        )
        .unwrap();

        // Legacy wayfire.ini with grp:ctrl_shift_toggle in xkb_options accurately reflects
        // press-mode (switch_on_release = false) until toggled on.
        let legacy = load_language_config(&paths);
        assert_eq!(
            legacy.switch_shortcut,
            LayoutSwitchShortcut::Xkb("grp:ctrl_shift_toggle".to_string())
        );
        assert!(!legacy.switch_on_release);

        // Enabling switch_on_release routes Ctrl+Shift, Alt+Shift, Ctrl+Alt through Wayfire
        // [command] release-only modifier activators and strips grp:* while preserving caps:escape.
        for (opt, expected_binding) in [
            ("grp:ctrl_shift_toggle", "<ctrl> <shift>"),
            ("grp:alt_shift_toggle", "<alt> <shift>"),
            ("grp:ctrl_alt_toggle", "<ctrl> <alt>"),
        ] {
            let mut cfg = legacy.clone();
            cfg.switch_shortcut = LayoutSwitchShortcut::Xkb(opt.to_string());
            cfg.switch_on_release = true;
            assert!(cfg.switch_shortcut.supports_release_only());
            assert_eq!(
                cfg.switch_shortcut.active_release_binding(true),
                Some(expected_binding)
            );

            apply_language_config(&paths, &cfg, false).unwrap();
            let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
            assert!(wf.contains("xkb_options = caps:escape\n"));
            assert!(!wf.contains("grp:"));
            assert!(wf.contains(&format!(
                "always_binding_switch_layout = {expected_binding}"
            )));
            assert!(wf.contains("command_switch_layout = kanso-settings language --next-layout"));

            // Reload maps the release-only binding back to the featured XKB preset + switch_on_release=true
            let reloaded = load_language_config(&paths);
            assert_eq!(reloaded, cfg);

            // Apply System-Wide still passes the native XKB grp:* option to the greetd login screen
            let sys_args = build_apply_system_args(&cfg).unwrap();
            assert!(sys_args.contains(&format!("--xkb-options={opt}")));
        }

        // Disabling switch_on_release restores XKB grp:* on press and removes [command] keys
        let mut press_cfg = load_language_config(&paths);
        press_cfg.switch_shortcut = LayoutSwitchShortcut::Xkb("grp:ctrl_shift_toggle".to_string());
        press_cfg.switch_on_release = false;
        apply_language_config(&paths, &press_cfg, false).unwrap();
        let wf_press = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(wf_press.contains("xkb_options = caps:escape,grp:ctrl_shift_toggle"));
        assert!(!wf_press.contains(WAYFIRE_SWITCH_BINDING_KEY));
        assert!(!wf_press.contains(WAYFIRE_SWITCH_COMMAND_KEY));
        assert_eq!(load_language_config(&paths), press_cfg);

        // Non-release-only presets (e.g. Super+Space, Caps Lock, Both Shifts) keep using xkb_options
        // even when switch_on_release is enabled, and preserve switch_on_release = true in language.ini.
        for opt in [
            "grp:win_space_toggle",
            "grp:caps_toggle",
            "grp:shifts_toggle",
        ] {
            let mut cfg = press_cfg.clone();
            cfg.switch_shortcut = LayoutSwitchShortcut::Xkb(opt.to_string());
            cfg.switch_on_release = true;
            assert!(!cfg.switch_shortcut.supports_release_only());
            apply_language_config(&paths, &cfg, false).unwrap();
            let wf = fs::read_to_string(paths.wayfire_ini()).unwrap();
            assert!(wf.contains(&format!("xkb_options = caps:escape,{opt}")));
            assert!(!wf.contains(WAYFIRE_SWITCH_BINDING_KEY));
            assert_eq!(load_language_config(&paths), cfg);
        }
    }

    #[test]
    fn detects_wayfire_binding_conflicts_regardless_of_modifier_order() {
        let wf = "[wm-actions]\ntoggle_always_on_top = <super> <shift> KEY_T\n\n[command]\nbinding_lock = <super> KEY_L\nalways_binding_switch_layout = <super> KEY_GRAVE\n";
        assert_eq!(
            find_wayfire_binding_conflict(wf, "<super> KEY_L").as_deref(),
            Some("command/binding_lock")
        );
        assert_eq!(
            find_wayfire_binding_conflict(wf, "<shift> <super> KEY_T").as_deref(),
            Some("wm-actions/toggle_always_on_top")
        );
        // Self-binding is ignored
        assert_eq!(find_wayfire_binding_conflict(wf, "<super> KEY_GRAVE"), None);
        assert_eq!(
            find_wayfire_binding_conflict(wf, "<ctrl> <alt> KEY_SPACE"),
            None
        );
    }

    #[test]
    fn parses_evdev_xml_layouts_and_variants() {
        let sample = r#"
<xkbConfigRegistry>
  <layoutList>
    <layout>
      <configItem>
        <name>us</name>
        <shortDescription>en</shortDescription>
        <description>English (US)</description>
      </configItem>
      <variantList>
        <variant>
          <configItem>
            <name>colemak</name>
            <description>English (Colemak)</description>
          </configItem>
        </variant>
      </variantList>
    </layout>
    <layout>
      <configItem>
        <name>ua</name>
        <shortDescription>uk</shortDescription>
        <description>Ukrainian</description>
      </configItem>
    </layout>
  </layoutList>
</xkbConfigRegistry>"#;
        let layouts = parse_evdev_xml_layouts(sample);
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].name, "us");
        assert_eq!(layouts[0].variants.len(), 1);
        assert_eq!(layouts[0].variants[0].name, "colemak");
        assert_eq!(layouts[1].name, "ua");
    }

    #[test]
    fn computes_format_previews_from_glibc_locale_files_with_copy_inheritance() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.i18n_locales_dir()).unwrap();
        fs::write(
            paths.i18n_locales_dir().join("i18n"),
            "LC_MEASUREMENT\nmeasurement 1\nEND LC_MEASUREMENT\nLC_PAPER\nheight 297\nwidth 210\nEND LC_PAPER\n",
        )
        .unwrap();
        fs::write(
            paths.i18n_locales_dir().join("de_DE"),
            "escape_char /\n\
LC_IDENTIFICATION\nlanguage \"German\"\nterritory \"Germany\"\nEND LC_IDENTIFICATION\n\
LC_MONETARY\ncurrency_symbol \"€\"\np_cs_precedes 0\np_sep_by_space 1\nfrac_digits 2\nEND LC_MONETARY\n\
LC_NUMERIC\ndecimal_point \",\"\nthousands_sep \".\"\nEND LC_NUMERIC\n\
LC_TIME\nday \"Sonntag\";\"Montag\";\"Dienstag\";\"Mittwoch\";\"Donnerstag\";\"Freitag\";\"Samstag\"\n\
abday \"So\";\"Mo\";\"Di\";\"Mi\";\"Do\";\"Fr\";\"Sa\"\n\
mon \"Januar\";\"Februar\";\"März\";\"April\";\"Mai\";\"Juni\";\"Juli\";\"August\";\"September\";\"Oktober\";\"November\";\"Dezember\"\n\
abmon \"Jan\";\"Feb\";\"Mär\";\"Apr\";\"Mai\";\"Jun\";\"Jul\";\"Aug\";\"Sep\";\"Okt\";\"Nov\";\"Dez\"\n\
d_fmt \"%d.%m.%Y\"\nt_fmt \"%T\"\nfirst_weekday 2\nEND LC_TIME\n\
LC_MEASUREMENT\ncopy \"i18n\"\nEND LC_MEASUREMENT\n\
LC_PAPER\ncopy \"i18n\"\nEND LC_PAPER\n",
        )
        .unwrap();

        let p = compute_format_preview(
            &paths,
            "de_DE.UTF-8",
            MeasurementOverride::FromRegion,
            PaperOverride::FromRegion,
        );
        assert_eq!(p.date_short, "06.12.2026");
        assert_eq!(p.date_long, "Sonntag, 6 Dezember 2026");
        assert_eq!(p.time_sample, "15:48");
        assert_eq!(p.number_sample, "1.234.567,89");
        assert_eq!(p.currency_sample, "1.234,50 €");
        assert!(p.measurement_label.starts_with("Metric"));
        assert!(p.paper_label.starts_with("A4"));
        assert_eq!(p.first_weekday_label, "Monday");

        // Independent overrides take effect
        let p_imp = compute_format_preview(
            &paths,
            "de_DE.UTF-8",
            MeasurementOverride::Imperial,
            PaperOverride::Letter,
        );
        assert!(p_imp.measurement_label.starts_with("Imperial"));
        assert!(p_imp.paper_label.starts_with("US Letter"));
    }

    #[test]
    fn missing_generated_locales_excludes_c_utf8_and_already_generated() {
        let cfg = LanguageConfig {
            preferred_languages: vec!["uk_UA.UTF-8".to_string(), "en_US.UTF-8".to_string()],
            formats_locale: Some("de_DE.UTF-8".to_string()),
            measurement_override: MeasurementOverride::Metric, // uses C.UTF-8
            ..LanguageConfig::default()
        };

        let generated = BTreeSet::from(["C.UTF-8".to_string(), "en_US.UTF-8".to_string()]);
        let missing = cfg.missing_generated_locales(&generated);
        assert_eq!(
            missing,
            vec!["uk_UA.UTF-8".to_string(), "de_DE.UTF-8".to_string()]
        );
    }

    #[test]
    fn parses_cli_shortcuts_and_layout_specs() {
        assert_eq!(
            LayoutSwitchShortcut::parse_cli("super+space"),
            Some(LayoutSwitchShortcut::Xkb(
                "grp:win_space_toggle".to_string()
            ))
        );
        assert_eq!(
            LayoutSwitchShortcut::parse_cli("alt+shift"),
            Some(LayoutSwitchShortcut::Xkb(
                "grp:alt_shift_toggle".to_string()
            ))
        );
        assert_eq!(
            LayoutSwitchShortcut::parse_cli("ctrl+alt"),
            Some(LayoutSwitchShortcut::Xkb("grp:ctrl_alt_toggle".to_string()))
        );
        assert_eq!(
            LayoutSwitchShortcut::parse_cli("none"),
            Some(LayoutSwitchShortcut::None)
        );
        assert_eq!(
            LayoutSwitchShortcut::parse_cli("custom:<super> KEY_GRAVE"),
            Some(LayoutSwitchShortcut::Custom(
                "<super> KEY_GRAVE".to_string()
            ))
        );
        assert_eq!(
            KeyboardLayoutEntry::parse_spec("ua(phonetic)"),
            Some(KeyboardLayoutEntry::new("ua", "phonetic"))
        );
        assert_eq!(
            KeyboardLayoutEntry::parse_spec("us:colemak"),
            Some(KeyboardLayoutEntry::new("us", "colemak"))
        );
        assert_eq!(KeyboardLayoutEntry::parse_spec("bad layout!"), None);
    }

    #[test]
    fn live_system_xkb_and_locale_catalogs_parse_cleanly_when_present() {
        let paths = KansoPaths::new("/tmp", "/");
        if paths.xkb_evdev_xml().is_file() {
            let xkb = discover_xkb_catalog(&paths);
            assert!(xkb.layouts.len() >= 50, "expected >=50 XKB layouts");
            assert!(xkb.find_layout("us").is_some());
            assert!(xkb.find_layout("de").is_some());
            assert!(xkb.find_layout("ua").is_some());
        }
        if paths.i18n_supported().is_file() {
            let locs = discover_locales(&paths);
            assert!(locs.len() >= 100, "expected >=100 UTF-8 locales");
            assert!(locs.iter().any(|l| l.code == "en_US.UTF-8"));
            assert!(locs.iter().any(|l| l.code == "de_DE.UTF-8"));
            let jp = compute_format_preview(
                &paths,
                "ja_JP.UTF-8",
                MeasurementOverride::FromRegion,
                PaperOverride::FromRegion,
            );
            assert!(!jp.date_short.is_empty());
            assert!(!jp.currency_sample.is_empty());
        }
    }

    #[test]
    fn xkb_search_ranks_exact_base_layout_before_cross_layout_variants() {
        let ru_base = score_xkb_search_match("Russian", "ru", "ru", "Russian", "", "").unwrap();
        let ru_phonetic = score_xkb_search_match(
            "Russian",
            "ru",
            "ru",
            "Russian",
            "phonetic",
            "Russian (phonetic)",
        )
        .unwrap();
        let by_ru = score_xkb_search_match(
            "Russian",
            "by",
            "be",
            "Belarusian",
            "ru",
            "Russian (Belarus)",
        )
        .unwrap();
        let kz_ru = score_xkb_search_match(
            "Russian",
            "kz",
            "kk",
            "Kazakh",
            "kazrus",
            "Kazakh (with Russian)",
        )
        .unwrap();

        assert!(ru_base < ru_phonetic);
        assert!(ru_phonetic < by_ru);
        assert!(by_ru < kz_ru);

        // Exact code search ("us") ranks English (US) above substring matches like Russian
        let us_base = score_xkb_search_match("us", "us", "en", "English (US)", "", "").unwrap();
        let ru_sub = score_xkb_search_match("us", "ru", "ru", "Russian", "", "").unwrap();
        assert!(us_base < ru_sub);

        // Variant search ("colemak") surfaces exact colemak variant above colemak_dh
        let us_colemak = score_xkb_search_match(
            "colemak",
            "us",
            "en",
            "English (US)",
            "colemak",
            "English (Colemak)",
        )
        .unwrap();
        let us_colemak_dh = score_xkb_search_match(
            "colemak",
            "us",
            "en",
            "English (US)",
            "colemak_dh",
            "English (Colemak-DH)",
        )
        .unwrap();
        assert!(us_colemak < us_colemak_dh);
    }

    #[test]
    fn locale_search_ranks_canonical_primary_locale_first() {
        let ru_ru = LocaleInfo {
            code: "ru_RU.UTF-8".to_string(),
            display_name: "Russian (Russia)".to_string(),
            native_name: "Русский".to_string(),
            is_generated: false,
        };
        let ru_ua = LocaleInfo {
            code: "ru_UA.UTF-8".to_string(),
            display_name: "Russian (Ukraine)".to_string(),
            native_name: "Русский".to_string(),
            is_generated: false,
        };
        let be_by = LocaleInfo {
            code: "be_BY.UTF-8".to_string(),
            display_name: "Belarusian (Belarus)".to_string(),
            native_name: "Беларуская".to_string(),
            is_generated: false,
        };

        let s_ru_ru = score_locale_search_match("russian", &ru_ru).unwrap();
        let s_ru_ua = score_locale_search_match("russian", &ru_ua).unwrap();
        assert!(s_ru_ru < s_ru_ua);
        assert!(score_locale_search_match("russian", &be_by).is_none());
    }

    #[test]
    fn region_format_presets_cover_all_four_styles_and_fallbacks() {
        assert_eq!(RegionFormatPreset::ALL.len(), 4);
        assert_eq!(RegionFormatPreset::Us.locale(), "en_US.UTF-8");
        assert_eq!(RegionFormatPreset::InternationalUk.locale(), "en_GB.UTF-8");
        assert_eq!(RegionFormatPreset::Iso8601.locale(), "en_SE.UTF-8");
        assert_eq!(RegionFormatPreset::EuropeanDotted.locale(), "de_DE.UTF-8");

        assert_eq!(
            RegionFormatPreset::parse("us"),
            Some(RegionFormatPreset::Us)
        );
        assert_eq!(
            RegionFormatPreset::parse("en_GB.UTF-8"),
            Some(RegionFormatPreset::InternationalUk)
        );
        assert_eq!(
            RegionFormatPreset::parse("iso"),
            Some(RegionFormatPreset::Iso8601)
        );
        assert_eq!(
            RegionFormatPreset::from_locale("en_DK.UTF-8"),
            Some(RegionFormatPreset::Iso8601)
        );
        assert_eq!(
            RegionFormatPreset::parse("eu"),
            Some(RegionFormatPreset::EuropeanDotted)
        );
        assert_eq!(RegionFormatPreset::parse("bogus"), None);

        assert_eq!(
            RegionFormatPreset::for_locale_fallback("ru_RU.UTF-8"),
            RegionFormatPreset::EuropeanDotted
        );
        assert_eq!(
            RegionFormatPreset::for_locale_fallback("sv_SE.UTF-8"),
            RegionFormatPreset::Iso8601
        );
        assert_eq!(
            RegionFormatPreset::for_locale_fallback("en_AU.UTF-8"),
            RegionFormatPreset::InternationalUk
        );
        assert_eq!(
            RegionFormatPreset::for_locale_fallback("en_US.UTF-8"),
            RegionFormatPreset::Us
        );

        for preset in RegionFormatPreset::ALL {
            assert!(
                DEFAULT_REGION_FORMAT_LOCALES.contains(&preset.locale()),
                "preset {} must be included in DEFAULT_REGION_FORMAT_LOCALES",
                preset.locale()
            );
        }
    }
}
