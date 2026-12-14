use crate::acrylic::{read_theme_mode, ThemeMode};
use crate::fs_util::write_or_plan;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MAX_CUSTOM_WALLPAPERS: usize = 12;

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

pub fn wallpaper_display_name(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("kanso-dark.png") => "Kanso Dark".to_string(),
        Some("kanso-light.png") => "Kanso Light".to_string(),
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

/// Discovers Kanso's built-in wallpapers (`Kanso Dark`, `Kanso Light`, plus any extra
/// images installed under `/usr/share/backgrounds/kanso/`).
pub fn discover_builtin_wallpapers(paths: &KansoPaths) -> Vec<WallpaperEntry> {
    let dark = paths.default_wallpaper(true);
    let light = paths.default_wallpaper(false);
    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for p in [dark, light] {
        seen.insert(p.clone());
        entries.push(WallpaperEntry {
            label: wallpaper_display_name(&p),
            path: p,
            builtin: true,
        });
    }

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WallpaperLibraryDisk {
    #[serde(default)]
    custom: Vec<PathBuf>,
}

/// Persisted list of user-added/recent custom wallpapers (`~/.config/kanso/wallpapers.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WallpaperLibrary {
    pub custom: Vec<PathBuf>,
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
            if is_builtin_wallpaper(paths, &path) || !is_supported_wallpaper_file(&path) {
                continue;
            }
            if seen.insert(path.clone()) {
                custom.push(path);
                if custom.len() >= MAX_CUSTOM_WALLPAPERS {
                    break;
                }
            }
        }
        Self { custom }
    }

    pub fn save(&self, paths: &KansoPaths, dry_run: bool) -> io::Result<String> {
        let disk = WallpaperLibraryDisk {
            custom: self.custom.clone(),
        };
        let mut json = serde_json::to_string_pretty(&disk)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        json.push('\n');
        write_or_plan(&paths.wallpapers_json(), &json, dry_run)
    }

    /// Adds or promotes `path` to the front of custom wallpapers if it is not a built-in backdrop.
    /// Returns `true` if the list changed.
    pub fn remember(&mut self, paths: &KansoPaths, path: &Path) -> bool {
        if is_builtin_wallpaper(paths, path) {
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

    /// Returns the unified ordered gallery: built-in Kanso wallpapers first, followed by
    /// saved custom wallpapers (ensuring `current` appears even if set out-of-band).
    pub fn all_entries(&self, paths: &KansoPaths, current: &Path) -> Vec<WallpaperEntry> {
        let mut entries = discover_builtin_wallpapers(paths);
        let mut seen: HashSet<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();

        if !seen.contains(current) && current.is_file() {
            seen.insert(current.to_path_buf());
            entries.push(WallpaperEntry {
                label: wallpaper_display_name(current),
                path: current.to_path_buf(),
                builtin: false,
            });
        }

        for path in &self.custom {
            if seen.insert(path.clone()) && path.is_file() {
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

    if !is_builtin_wallpaper(paths, wallpaper) {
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

        let entries = reloaded.all_entries(&paths, &wp1);
        assert_eq!(entries.len(), 4);
        assert!(entries[0].builtin && entries[0].label == "Kanso Dark");
        assert!(entries[1].builtin && entries[1].label == "Kanso Light");
        assert!(!entries[2].builtin && entries[2].path == wp1);
        assert!(!entries[3].builtin && entries[3].path == wp2);

        assert!(reloaded.remove(&wp2));
        reloaded.save(&paths, false).unwrap();
        assert_eq!(WallpaperLibrary::load(&paths).custom, vec![wp1]);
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
