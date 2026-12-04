use crate::fs_util::write_or_plan;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::process::Command;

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontConfig {
    pub ui_family: String,
    pub ui_size: f64,
    pub mono_family: String,
    pub mono_size: f64,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            ui_family: "Google Sans".to_string(),
            ui_size: 10.0,
            mono_family: "JetBrainsMono Nerd Font".to_string(),
            mono_size: 10.5,
        }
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

/// Loads the user's current UI & Monospace font configuration from GTK3 `settings.ini` and `foot.ini`.
pub fn load_font_config(paths: &KansoPaths) -> FontConfig {
    let mut cfg = FontConfig::default();

    if let Ok(gtk) = fs::read_to_string(paths.gtk3_settings_ini()) {
        if let Some(raw) = get_key(&gtk, "Settings", "gtk-font-name") {
            if let Some((fam, sz)) = parse_family_and_size(&raw) {
                cfg.ui_family = fam;
                cfg.ui_size = sz;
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

    cfg
}

/// Applies `FontConfig` atomically across GTK3/4 (`kanso-launcher` included), Qt5/6,
/// fontconfig, foot, swaync, hyprlock, and wayfire `pixdecor`.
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

    // 1. GTK3 & GTK4 settings.ini
    let gtk_font_val = format!("{ui_fam} {ui_sz_int}");
    let gtk_updates = BTreeMap::from([(
        "Settings".to_string(),
        BTreeMap::from([("gtk-font-name".to_string(), gtk_font_val.clone())]),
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

    // 3. Fontconfig (~/.config/fontconfig/fonts.conf) with automatic multilingual companions
    let installed_all = query_fc_list(&["--format=%{family}\n"]);
    let companions = find_script_companions(ui_fam, &installed_all);
    let fc_xml = render_fontconfig_xml_with_companions(ui_fam, mono_fam, &companions);
    actions.push(write_or_plan(&paths.fontconfig_xml(), &fc_xml, dry_run)?);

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

    // 6. Wayfire pixdecor title_font (mirrors .kanso-window-title scale from typography.css, e.g. 1.2x -> 10pt -> 12pt)
    if paths.wayfire_ini().is_file() {
        let text = fs::read_to_string(paths.wayfire_ini())?;
        let window_title_scale = crate::typography::window_title_scale(paths);
        let title_pt = ((ui_sz * window_title_scale).round() as i32).max(1);
        let title_font_val = format!("{ui_fam} Bold {title_pt}");
        let updates = BTreeMap::from([(
            "pixdecor".to_string(),
            BTreeMap::from([("title_font".to_string(), title_font_val)]),
        )]);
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

    // 8. Live desktop portal / gsettings + swaync/kanso-launcher/kanso-switcher reload
    let mono_gsettings = format!("{mono_fam} {mono_sz_int}");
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
        ("swaync-client", &["--reload-css"]),
        ("kanso-launcher", &["reload"]),
        ("kanso-switcher", &["reload"]),
    ];

    for (bin, args) in cmds {
        if dry_run {
            actions.push(format!("[DRY-RUN] exec {bin} {}", args.join(" ")));
        } else if paths.is_live_home() {
            let _ = Command::new(bin).args(*args).status();
        }
    }

    // 9. Taskbar (sfwbar.config) font family sync + automatic legacy px -> rem upgrade.
    // Font-size-only changes leave sfwbar.config unchanged and rescale live via GSettings + rem.
    if paths.sfwbar_config().is_file() {
        let mut tb = crate::taskbar::load_taskbar_config(paths);
        tb.font_family = ui_fam.to_string();
        let sfwbar_actions =
            crate::taskbar::apply_taskbar_config_with_restart(paths, &tb, dry_run, false)?;
        let sfwbar_changed = sfwbar_actions.iter().any(|a| a.starts_with("[UPDATED]"));
        actions.extend(sfwbar_actions);
        if sfwbar_changed && paths.is_live_home() {
            crate::taskbar::restart_sfwbar()?;
            actions.push("[RESTARTED] sfwbar".to_string());
        }
    }

    Ok(actions)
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

    format!(
        "<?xml version=\"1.0\"?>\n\
<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
<!-- Kanso OS — Default system-wide font aliases (managed atomically by kanso-settings) -->\n\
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
        };

        let actions = apply_font_config(&paths, &next, false).unwrap();
        assert!(actions.len() >= 7);

        let reloaded = load_font_config(&paths);
        assert_eq!(reloaded.ui_family, "Inter");
        assert!((reloaded.ui_size - 11.0).abs() < 0.01);
        assert_eq!(reloaded.mono_family, "IBM Plex Mono");
        assert!((reloaded.mono_size - 11.5).abs() < 0.01);

        let fc = fs::read_to_string(paths.fontconfig_xml()).unwrap();
        assert!(fc.contains("<family>Inter</family>"));
        assert!(fc.contains("<family>IBM Plex Mono</family>"));
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("title_font = Inter Bold 13"));
        assert!(fs::read_to_string(paths.swaync_style())
            .unwrap()
            .contains("\"Inter\""));
        let hypr = fs::read_to_string(paths.hyprlock_conf()).unwrap();
        assert!(hypr.contains("font_family = Inter"));
        assert!(hypr.contains("font_size = 70"));
        let sfw = fs::read_to_string(paths.sfwbar_config()).unwrap();
        assert!(sfw.contains("font-family: \"Inter\", sans-serif;"));
        assert!(sfw.contains("font-size: 1.2rem;"));

        // Proportional 1.2x window-title scaling at 14pt (14 * 1.2 = 16.8 -> 17) and
        // size-only update leaves sfwbar.config unchanged (live rem scaling).
        let larger = FontConfig {
            ui_size: 14.0,
            ..next
        };
        let actions2 = apply_font_config(&paths, &larger, false).unwrap();
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("title_font = Inter Bold 17"));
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
}
