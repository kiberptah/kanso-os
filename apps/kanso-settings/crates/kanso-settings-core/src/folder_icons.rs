use crate::acrylic::{RgbaColor, ThemeMode};
use crate::ini::get_key;
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

/// Controls how desktop/Thunar folder icons are tinted.
///
/// Kanso OS ships neutral-gray Papirus folders by default in `/usr/share/icons/Kanso-{Dark,Light}`
/// so folders are never Papirus blue by default. When [`FolderColor::Accent`] is selected and the
/// active system accent is chromatic, a thin per-user icon theme overlay
/// (`~/.local/share/icons/Kanso-{Dark,Light}-{a,b}`) recolors Papirus folder SVGs to match the
/// active system accent and flips A/B slots for instant live GTK3/GTK4 reload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderColor {
    Accent,
    #[default]
    Gray,
}

impl FolderColor {
    pub const ALL: [Self; 2] = [Self::Accent, Self::Gray];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accent => "accent",
            Self::Gray => "gray",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Accent => "Accent",
            Self::Gray => "Gray",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "accent" | "system" | "system-accent" => Some(Self::Accent),
            "gray" | "grey" | "neutral" => Some(Self::Gray),
            _ => None,
        }
    }
}

/// Three-tone Papirus Material folder palette derived from the active system accent color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPalette {
    /// Front folder face (replaces Papirus `#5294e2`).
    pub body: String,
    /// Darker back tab (replaces Papirus `#4877b1`).
    pub tab: String,
    /// Inner glyph / emblem (replaces Papirus `#1d344f`).
    pub glyph: String,
}

const PAPIRUS_BLUE_BODY: &str = "#5294e2";
const PAPIRUS_BLUE_TAB: &str = "#4877b1";
const PAPIRUS_BLUE_GLYPH: &str = "#1d344f";
const STAMP_FILENAME: &str = ".kanso-folder-stamp";
const OVERLAY_SIZES: [u32; 2] = [24, 48];

fn srgb_to_linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: RgbaColor) -> f64 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

fn blend_toward_white(c: RgbaColor, amount: f64) -> RgbaColor {
    let t = amount.clamp(0.0, 1.0);
    RgbaColor::new(
        c.r + (1.0 - c.r) * t,
        c.g + (1.0 - c.g) * t,
        c.b + (1.0 - c.b) * t,
        1.0,
    )
}

fn format_hex_lower(c: RgbaColor) -> String {
    let (r, g, b) = c.to_rgb_u8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Derives a harmonious 3-tone Papirus folder palette from `accent` when `folder_color` is
/// [`FolderColor::Accent`].
///
/// Returns `None` when [`FolderColor::Gray`] is selected or when `accent` is achromatic
/// (e.g. Kanso's default Graphite accent), in which case the base `Kanso-{Dark,Light}` icon theme
/// already provides Papirus neutral-gray folders (`#8e8e8e` / `#727272` / `#323232`).
pub fn derive_folder_palette(
    accent: RgbaColor,
    folder_color: FolderColor,
) -> Option<FolderPalette> {
    if folder_color == FolderColor::Gray {
        return None;
    }
    let max_c = accent.r.max(accent.g).max(accent.b);
    let min_c = accent.r.min(accent.g).min(accent.b);
    let chroma = max_c - min_c;
    let hsv = accent.to_hsv();
    if chroma < 0.08 || hsv.s < 0.12 {
        return None;
    }

    let body_s = hsv.s.clamp(0.18, 1.0);
    let body_v = hsv.v.clamp(0.36, 0.86);
    let body = RgbaColor::from_hsv(hsv.h, body_s, body_v);
    let tab = RgbaColor::from_hsv(
        hsv.h,
        (body_s * 1.04).min(1.0),
        (body_v * 0.78).clamp(0.18, 0.75),
    );
    let glyph = if relative_luminance(body) >= 0.18 {
        RgbaColor::from_hsv(
            hsv.h,
            (body_s * 1.15).min(1.0),
            (body_v * 0.34).clamp(0.10, 0.35),
        )
    } else {
        blend_toward_white(body, 0.82)
    };

    Some(FolderPalette {
        body: format_hex_lower(body),
        tab: format_hex_lower(tab),
        glyph: format_hex_lower(glyph),
    })
}

pub const fn base_icon_theme(mode: ThemeMode) -> &'static str {
    mode.base_icon_theme()
}

pub fn is_mode_accent_icon_slot(theme: &str, mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Dark => theme == "Kanso-Dark-a" || theme == "Kanso-Dark-b",
        ThemeMode::Light => theme == "Kanso-Light-a" || theme == "Kanso-Light-b",
    }
}

pub fn next_accent_icon_theme(current: &str, mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => {
            if current.trim() == "Kanso-Dark-a" {
                "Kanso-Dark-b"
            } else {
                "Kanso-Dark-a"
            }
        }
        ThemeMode::Light => {
            if current.trim() == "Kanso-Light-a" {
                "Kanso-Light-b"
            } else {
                "Kanso-Light-a"
            }
        }
    }
}

pub fn read_current_icon_theme(paths: &KansoPaths) -> String {
    if paths.is_live_home() {
        if let Ok(output) = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "icon-theme"])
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
        if let Some(val) = get_key(&ini, "Settings", "gtk-icon-theme-name") {
            return val;
        }
    }
    String::new()
}

fn render_overlay_index_theme(slot_name: &str, mode: ThemeMode) -> String {
    let base = base_icon_theme(mode);
    let papirus = match mode {
        ThemeMode::Dark => "Papirus-Dark",
        ThemeMode::Light => "Papirus-Light",
    };
    format!(
        "[Icon Theme]\n\
Name={slot_name}\n\
Comment=Kanso OS dynamic accent folder overlay ({mode})\n\
Inherits={base},{papirus},hicolor\n\
Example=folder\n\
FollowsColorScheme=true\n\
\n\
Directories=24x24/places,24x24@2x/places,48x48/places,48x48@2x/places\n\
\n\
[24x24/places]\n\
Context=Places\n\
Size=24\n\
MinSize=16\n\
MaxSize=31\n\
Type=Scalable\n\
\n\
[24x24@2x/places]\n\
Context=Places\n\
Size=24\n\
Scale=2\n\
MinSize=16\n\
MaxSize=31\n\
Type=Scalable\n\
\n\
[48x48/places]\n\
Context=Places\n\
Size=48\n\
MinSize=32\n\
MaxSize=512\n\
Type=Scalable\n\
\n\
[48x48@2x/places]\n\
Context=Places\n\
Size=48\n\
Scale=2\n\
MinSize=32\n\
MaxSize=512\n\
Type=Scalable\n",
        mode = mode.as_str(),
    )
}

fn is_papirus_blue_folder_file(file_name: &str) -> bool {
    file_name.contains("-blue-")
        || file_name == "folder-blue.svg"
        || file_name == "folder-blue-open.svg"
}

fn recolor_papirus_svg(svg: &str, palette: &FolderPalette) -> String {
    svg.replace(PAPIRUS_BLUE_BODY, &palette.body)
        .replace(PAPIRUS_BLUE_TAB, &palette.tab)
        .replace(PAPIRUS_BLUE_GLYPH, &palette.glyph)
}

fn materialize_accent_folder_slot(
    papirus_root: &Path,
    slot_dir: &Path,
    slot_name: &str,
    mode: ThemeMode,
    palette: &FolderPalette,
    stamp: &str,
) -> io::Result<()> {
    if slot_dir.exists() {
        fs::remove_dir_all(slot_dir)?;
    }
    fs::create_dir_all(slot_dir)?;

    for sz in OVERLAY_SIZES {
        let size_dir_name = format!("{sz}x{sz}");
        let src_places = papirus_root.join(&size_dir_name).join("places");
        if !src_places.is_dir() {
            continue;
        }
        let dst_places = slot_dir.join(&size_dir_name).join("places");
        fs::create_dir_all(&dst_places)?;

        let src_places_canon = fs::canonicalize(&src_places).unwrap_or_else(|_| src_places.clone());
        let mut entries: Vec<_> = fs::read_dir(&src_places)?.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let file_name_os = entry.file_name();
            let Some(file_name) = file_name_os.to_str() else {
                continue;
            };
            if !file_name.ends_with(".svg") || file_name.contains("-blue") {
                continue;
            }
            let entry_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                continue;
            };
            if !meta.file_type().is_symlink() {
                continue;
            }
            let Ok(link_target) = fs::read_link(&entry_path) else {
                continue;
            };
            let Some(link_target_str) = link_target.to_str() else {
                continue;
            };
            let Ok(resolved) = fs::canonicalize(&entry_path) else {
                continue;
            };
            if resolved.parent() != Some(src_places_canon.as_path()) {
                continue;
            }
            let Some(resolved_name) = resolved.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !is_papirus_blue_folder_file(resolved_name) {
                continue;
            }

            let out_path = dst_places.join(file_name);
            if link_target_str.contains("-blue") {
                let raw = fs::read_to_string(&resolved)?;
                let recolored = recolor_papirus_svg(&raw, palette);
                fs::write(&out_path, recolored)?;
            } else {
                symlink(link_target_str, &out_path)?;
            }
        }

        let hi_dpi_link = slot_dir.join(format!("{size_dir_name}@2x"));
        symlink(&size_dir_name, &hi_dpi_link)?;
    }

    fs::write(
        slot_dir.join("index.theme"),
        render_overlay_index_theme(slot_name, mode),
    )?;
    fs::write(slot_dir.join(STAMP_FILENAME), stamp)?;
    Ok(())
}

/// Ensures the active icon theme reflects `(mode, accent, folder_color)` and returns
/// `(icon_theme_name, changed, action_log)`.
///
/// - When neutral gray folders are desired (`FolderColor::Gray` or an achromatic accent like
///   Graphite), returns the base `Kanso-Dark` / `Kanso-Light` icon theme directly.
/// - When a chromatic accent folder color is desired, writes recolored Papirus folder SVGs into
///   the inactive `~/.local/share/icons/Kanso-{Dark,Light}-{a,b}` slot and flips to it so running
///   GTK3/Thunar windows reload folder icons live without restarting.
pub fn sync_folder_icon_theme(
    paths: &KansoPaths,
    mode: ThemeMode,
    accent: RgbaColor,
    folder_color: FolderColor,
    dry_run: bool,
) -> io::Result<(String, bool, Vec<String>)> {
    let current = read_current_icon_theme(paths);
    let base = base_icon_theme(mode);

    let Some(palette) = derive_folder_palette(accent, folder_color) else {
        let changed = !current.is_empty() && current != base;
        return Ok((base.to_string(), changed, Vec::new()));
    };

    let papirus_root = paths.papirus_icons_dir();
    if !papirus_root.join("24x24").join("places").is_dir() {
        let changed = !current.is_empty() && current != base;
        return Ok((base.to_string(), changed, Vec::new()));
    }

    let stamp = format!(
        "{}:{}:{}:{}",
        mode.as_str(),
        palette.body,
        palette.tab,
        palette.glyph
    );

    // Fast path: active icon theme is already a slot for this mode with the exact palette.
    if is_mode_accent_icon_slot(&current, mode) {
        let current_stamp = paths.user_icons_dir().join(&current).join(STAMP_FILENAME);
        if fs::read_to_string(&current_stamp).ok().as_deref() == Some(stamp.as_str()) {
            return Ok((current, false, Vec::new()));
        }
    }

    let target = next_accent_icon_theme(&current, mode);
    let slot_dir = paths.user_icons_dir().join(target);
    if dry_run {
        return Ok((
            target.to_string(),
            true,
            vec![format!(
                "[DRY-RUN] generate accent folder icon theme {} (body={}, tab={}, glyph={})",
                slot_dir.display(),
                palette.body,
                palette.tab,
                palette.glyph
            )],
        ));
    }

    materialize_accent_folder_slot(&papirus_root, &slot_dir, target, mode, &palette, &stamp)?;
    Ok((
        target.to_string(),
        true,
        vec![format!(
            "[GENERATED] {} (folder_accent={})",
            slot_dir.display(),
            palette.body
        )],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acrylic::AccentPreset;

    fn make_mock_papirus(sys_root: &Path) {
        let blue_folder = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24">
 <path style="fill:#4877b1" d="M2,4 H22 V18 H2 Z"/>
 <rect style="fill:#e4e4e4" x="4" y="7" width="16" height="8"/>
 <rect style="fill:#5294e2" x="2" y="9" width="20" height="12"/>
 <path style="fill:#1d344f" d="M8,12 H16 V16 H8 Z"/>
</svg>"##;
        for sz in OVERLAY_SIZES {
            let pdir = sys_root
                .join("usr/share/icons/Papirus")
                .join(format!("{sz}x{sz}/places"));
            fs::create_dir_all(&pdir).unwrap();
            fs::write(pdir.join("folder-blue.svg"), blue_folder).unwrap();
            fs::write(pdir.join("folder-blue-download.svg"), blue_folder).unwrap();
            fs::write(pdir.join("folder-grey.svg"), "<svg/>").unwrap();
            symlink("folder-blue.svg", pdir.join("folder.svg")).unwrap();
            symlink("folder-blue-download.svg", pdir.join("folder-download.svg")).unwrap();
            symlink("folder.svg", pdir.join("inode-directory.svg")).unwrap();
            symlink("folder-download.svg", pdir.join("folder-downloads.svg")).unwrap();
        }
    }

    #[test]
    fn palette_is_none_for_gray_mode_and_achromatic_graphite() {
        assert_eq!(
            derive_folder_palette(AccentPreset::Graphite.dark_color(), FolderColor::Accent),
            None
        );
        assert_eq!(
            derive_folder_palette(AccentPreset::Graphite.light_color(), FolderColor::Accent),
            None
        );
        assert_eq!(
            derive_folder_palette(AccentPreset::Amber.dark_color(), FolderColor::Gray),
            None
        );
        assert_eq!(
            derive_folder_palette(AccentPreset::Cobalt.light_color(), FolderColor::Gray),
            None
        );
    }

    #[test]
    fn palette_derives_distinct_tones_for_all_chromatic_presets_and_dark_custom() {
        for preset in AccentPreset::ALL {
            if preset == AccentPreset::Graphite {
                continue;
            }
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let p = derive_folder_palette(preset.color_for_mode(mode), FolderColor::Accent)
                    .expect("chromatic preset must derive folder palette");
                assert_ne!(p.body, p.tab);
                assert_ne!(p.body, p.glyph);
                assert!(p.body.starts_with('#') && p.body.len() == 7);
            }
        }
        // Very dark custom chromatic color gets a bright contrasting glyph.
        let dark_custom = RgbaColor::from_hex_str("#2a124d").unwrap();
        let p = derive_folder_palette(dark_custom, FolderColor::Accent).unwrap();
        let glyph_rgb = RgbaColor::from_hex_str(&p.glyph).unwrap();
        assert!(
            relative_luminance(glyph_rgb) > 0.65,
            "dark folder body should get a light glyph, got {}",
            p.glyph
        );
    }

    #[test]
    fn sync_folder_icon_theme_rotates_slots_caches_and_reverts_to_gray() {
        let base =
            std::env::temp_dir().join(format!("kanso-folder-icons-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        let sys = base.join("sys");
        make_mock_papirus(&sys);
        let paths = KansoPaths::new(&home, &sys);
        fs::create_dir_all(paths.gtk3_settings_ini().parent().unwrap()).unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-icon-theme-name=Kanso-Dark\n",
        )
        .unwrap();

        // Graphite default -> base Kanso-Dark (neutral gray), zero user slots created.
        let (theme, changed, actions) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Graphite.dark_color(),
            FolderColor::Accent,
            false,
        )
        .unwrap();
        assert_eq!(theme, "Kanso-Dark");
        assert!(!changed);
        assert!(actions.is_empty());

        // Dry-run Amber -> plans Kanso-Dark-a without writing files.
        let (dry_theme, dry_changed, dry_actions) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Amber.dark_color(),
            FolderColor::Accent,
            true,
        )
        .unwrap();
        assert_eq!(dry_theme, "Kanso-Dark-a");
        assert!(dry_changed);
        assert!(!dry_actions.is_empty());
        assert!(!paths.user_icons_dir().join("Kanso-Dark-a").exists());

        // Apply Amber -> creates Kanso-Dark-a with recolored SVGs and preserved chained symlinks.
        let (theme_a, changed_a, _) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Amber.dark_color(),
            FolderColor::Accent,
            false,
        )
        .unwrap();
        assert_eq!(theme_a, "Kanso-Dark-a");
        assert!(changed_a);
        let folder_svg = fs::read_to_string(
            paths
                .user_icons_dir()
                .join("Kanso-Dark-a/24x24/places/folder.svg"),
        )
        .unwrap();
        assert!(!folder_svg.contains(PAPIRUS_BLUE_BODY));
        assert!(!folder_svg.contains(PAPIRUS_BLUE_TAB));
        assert!(!folder_svg.contains(PAPIRUS_BLUE_GLYPH));
        assert_eq!(
            fs::read_link(
                paths
                    .user_icons_dir()
                    .join("Kanso-Dark-a/24x24/places/inode-directory.svg")
            )
            .unwrap(),
            Path::new("folder.svg")
        );

        // Simulate gtk-3.0/settings.ini updated to Kanso-Dark-a -> repeat with same Amber is a fast no-op.
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-icon-theme-name=Kanso-Dark-a\n",
        )
        .unwrap();
        let (theme_same, changed_same, _) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Amber.dark_color(),
            FolderColor::Accent,
            false,
        )
        .unwrap();
        assert_eq!(theme_same, "Kanso-Dark-a");
        assert!(!changed_same);

        // Switching Amber -> Sage rotates to inactive slot Kanso-Dark-b.
        let (theme_b, changed_b, _) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Sage.dark_color(),
            FolderColor::Accent,
            false,
        )
        .unwrap();
        assert_eq!(theme_b, "Kanso-Dark-b");
        assert!(changed_b);

        // Switching FolderColor -> Gray returns base Kanso-Dark (neutral gray).
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-icon-theme-name=Kanso-Dark-b\n",
        )
        .unwrap();
        let (theme_gray, changed_gray, _) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Dark,
            AccentPreset::Sage.dark_color(),
            FolderColor::Gray,
            false,
        )
        .unwrap();
        assert_eq!(theme_gray, "Kanso-Dark");
        assert!(changed_gray);

        // Switching to Light mode with Sage + Accent creates Kanso-Light-a.
        let (theme_light, changed_light, _) = sync_folder_icon_theme(
            &paths,
            ThemeMode::Light,
            AccentPreset::Sage.light_color(),
            FolderColor::Accent,
            false,
        )
        .unwrap();
        assert_eq!(theme_light, "Kanso-Light-a");
        assert!(changed_light);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn default_folder_color_is_gray() {
        assert_eq!(FolderColor::default(), FolderColor::Gray);
        assert_eq!(
            crate::acrylic::AcrylicConfig::kanso_default(ThemeMode::Dark).folder_color,
            FolderColor::Gray
        );
        assert_eq!(
            crate::acrylic::AcrylicConfig::kanso_default(ThemeMode::Light).folder_color,
            FolderColor::Gray
        );
    }
}
