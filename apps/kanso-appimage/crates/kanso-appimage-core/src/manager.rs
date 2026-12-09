//! AppImage lifecycle management: install, update, detached run, uninstall, orphan prune,
//! and headless health verification.

use crate::desktop::{
    parse_managed_desktop, render_integrated_desktop, ManagedDesktopRecord, RenderDesktopParams,
};
use crate::format::{sanitize_storage_filename, short_hash_hex};
use crate::inspect::{binary_on_path, inspect_appimage, shared_lib_installed, AppImageMetadata};
use crate::paths::{
    KansoAppImagePaths, DESKTOP_HANDLER_PATH, PRUNE_PATH_UNIT, PRUNE_SERVICE_UNIT,
    SYSTEM_MIMEAPPS_PATH, THUMBNAILER_PATH,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegratedAppSummary {
    pub id: String,
    pub app_key: String,
    pub name: String,
    pub version: Option<String>,
    pub comment: Option<String>,
    pub appimage_path: PathBuf,
    pub desktop_path: PathBuf,
    pub icon_path: Option<PathBuf>,
    pub binary_exists: bool,
}

impl From<ManagedDesktopRecord> for IntegratedAppSummary {
    fn from(rec: ManagedDesktopRecord) -> Self {
        let binary_exists = rec.appimage_path.is_file();
        Self {
            id: rec.id,
            app_key: rec.app_key,
            name: rec.name,
            version: rec.version,
            comment: rec.comment,
            appimage_path: rec.appimage_path,
            desktop_path: rec.desktop_path,
            icon_path: rec.icon_path,
            binary_exists,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct InstallOptions {
    /// If `true`, move the source file into `~/Applications/`; if `false`, copy it.
    pub move_source: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self { move_source: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallReport {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub appimage_path: PathBuf,
    pub desktop_path: PathBuf,
    pub icon_path: Option<PathBuf>,
    pub updated_existing: bool,
    pub removed_previous_binary: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallReport {
    pub id: String,
    pub name: String,
    pub removed_desktop: Option<PathBuf>,
    pub removed_icon: Option<PathBuf>,
    pub removed_appimage: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PruneReport {
    pub pruned: Vec<UninstallReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckReport {
    pub ok: bool,
    pub fuse2_available: bool,
    pub fuse3_available: bool,
    pub unsquashfs_available: bool,
    pub bsdtar_available: bool,
    pub desktop_handler_installed: bool,
    pub thumbnailer_installed: bool,
    pub system_mimeapps_installed: bool,
    pub prune_units_installed: bool,
    pub desktop_handler_path: String,
    pub thumbnailer_path: String,
    pub system_mimeapps_path: String,
    pub prune_path_unit: String,
    pub prune_service_unit: String,
    pub applications_dir: PathBuf,
    pub desktop_entries_dir: PathBuf,
    pub managed_icons_dir: PathBuf,
    pub theme_mode: String,
    pub active_tokens_css: PathBuf,
    pub integrated_count: usize,
    pub orphaned_count: usize,
}

/// Lists all Kanso-managed AppImage integrations found in `~/.local/share/applications/`.
pub fn list_integrated(paths: &KansoAppImagePaths) -> Vec<IntegratedAppSummary> {
    let dir = paths.desktop_entries_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !fname.starts_with("kanso-appimage-") || !fname.ends_with(".desktop") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&p) else {
            continue;
        };
        if let Some(rec) = parse_managed_desktop(&p, &content) {
            items.push(IntegratedAppSummary::from(rec));
        }
    }

    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    items
}

/// Checks if `source_path` is already the managed binary of an integrated AppImage.
pub fn find_integrated_by_binary_path(
    paths: &KansoAppImagePaths,
    source_path: &Path,
) -> Option<IntegratedAppSummary> {
    let canon_src = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    list_integrated(paths).into_iter().find(|item| {
        let canon_item =
            fs::canonicalize(&item.appimage_path).unwrap_or_else(|_| item.appimage_path.clone());
        canon_item == canon_src
    })
}

/// Finds an existing integrated entry matching a newly inspected AppImage's deterministic ID.
pub fn find_existing_for_metadata(
    paths: &KansoAppImagePaths,
    meta: &AppImageMetadata,
) -> Option<IntegratedAppSummary> {
    list_integrated(paths)
        .into_iter()
        .find(|item| item.id == meta.app_id || item.app_key == meta.app_key)
}

/// Resolves a user query (ID, desktop ID, or path to `.AppImage`) to a managed entry.
pub fn find_integrated_by_query(
    paths: &KansoAppImagePaths,
    query: &str,
) -> Option<IntegratedAppSummary> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalized_id = trimmed
        .strip_suffix(".desktop")
        .unwrap_or(trimmed)
        .strip_prefix("kanso-appimage-")
        .unwrap_or(trimmed);

    let items = list_integrated(paths);
    if let Some(found) = items
        .iter()
        .find(|i| i.id.eq_ignore_ascii_case(normalized_id))
    {
        return Some(found.clone());
    }

    let q_path = Path::new(trimmed);
    let canon_q = fs::canonicalize(q_path).unwrap_or_else(|_| q_path.to_path_buf());
    items.into_iter().find(|i| {
        let canon_item =
            fs::canonicalize(&i.appimage_path).unwrap_or_else(|_| i.appimage_path.clone());
        canon_item == canon_q
    })
}

/// Integrates (or updates) an AppImage into `~/Applications/`, `~/.local/share/icons/kanso-appimage/`,
/// and `~/.local/share/applications/` in a race-free order so `kanso-appimage-prune.path`
/// can never prune an in-flight installation or upgrade.
pub fn install_appimage(
    paths: &KansoAppImagePaths,
    source_path: &Path,
    opts: InstallOptions,
) -> Result<InstallReport, String> {
    let meta = inspect_appimage(source_path)?;
    install_inspected_appimage(paths, &meta, opts)
}

pub fn install_inspected_appimage(
    paths: &KansoAppImagePaths,
    meta: &AppImageMetadata,
    opts: InstallOptions,
) -> Result<InstallReport, String> {
    let apps_dir = paths.applications_storage_dir();
    let desktop_dir = paths.desktop_entries_dir();
    let icons_dir = paths.managed_icons_dir();

    fs::create_dir_all(&apps_dir)
        .map_err(|e| format!("failed to create '{}': {e}", apps_dir.display()))?;
    fs::create_dir_all(&desktop_dir)
        .map_err(|e| format!("failed to create '{}': {e}", desktop_dir.display()))?;
    fs::create_dir_all(&icons_dir)
        .map_err(|e| format!("failed to create '{}': {e}", icons_dir.display()))?;

    let existing = find_existing_for_metadata(paths, meta);

    // 1. Place the binary inside ~/Applications/ FIRST (race-free against systemd PathChanged prune).
    let canon_src =
        fs::canonicalize(&meta.source_path).unwrap_or_else(|_| meta.source_path.clone());
    let canon_apps_dir = fs::canonicalize(&apps_dir).unwrap_or_else(|_| apps_dir.clone());

    let dest_path = if canon_src.starts_with(&canon_apps_dir) {
        // Already inside ~/Applications — keep in place cleanly.
        canon_src.clone()
    } else {
        let dest_name = sanitize_storage_filename(&meta.file_name);
        let candidate = apps_dir.join(dest_name);
        place_binary(&meta.source_path, &candidate, opts.move_source)?;
        candidate
    };
    ensure_executable(&dest_path)?;

    // 2. Write content-hashed icon (so icon caches in kanso-launcher/sfwbar bust automatically on update).
    let mut new_icon_path: Option<PathBuf> = None;
    if let Some(ref icon) = meta.icon {
        let icon_hash = short_hash_hex(&icon.bytes);
        let icon_file = icons_dir.join(format!(
            "kanso-appimage-{}-{}.{}",
            meta.app_id,
            icon_hash,
            icon.format.extension()
        ));
        write_file_atomic(&icon_file, &icon.bytes)?;
        new_icon_path = Some(icon_file);
    }

    // 3. Atomically write the .desktop entry pointing to the already-present binary & icon.
    let desktop_path = paths.desktop_file_for_id(&meta.app_id);
    let rendered = render_integrated_desktop(&RenderDesktopParams {
        id: &meta.app_id,
        app_key: &meta.app_key,
        fallback_name: &meta.display_name,
        appimage_path: &dest_path,
        icon_path: new_icon_path.as_deref(),
        embedded: &meta.desktop,
    });
    write_file_atomic(&desktop_path, rendered.as_bytes())?;

    // 4. Post-commit cleanup of any superseded binary & old icon from an earlier version.
    let mut removed_previous_binary = None;
    if let Some(ref prev) = existing {
        if let Some(ref old_icon) = prev.icon_path {
            if new_icon_path.as_deref() != Some(old_icon.as_path()) {
                let _ = remove_if_inside_dir(old_icon, &icons_dir);
            }
        }
        let canon_dest = fs::canonicalize(&dest_path).unwrap_or_else(|_| dest_path.clone());
        let canon_prev =
            fs::canonicalize(&prev.appimage_path).unwrap_or_else(|_| prev.appimage_path.clone());
        if canon_prev != canon_dest
            && remove_if_inside_dir(&prev.appimage_path, &apps_dir).unwrap_or(false)
        {
            removed_previous_binary = Some(prev.appimage_path.clone());
        }
    }

    Ok(InstallReport {
        id: meta.app_id.clone(),
        name: meta.display_name.clone(),
        version: meta.version.clone(),
        appimage_path: dest_path,
        desktop_path,
        icon_path: new_icon_path,
        updated_existing: existing.is_some(),
        removed_previous_binary,
    })
}

/// Cleanly removes an integrated AppImage's `.desktop` entry, managed icon, and
/// `~/Applications/` binary.
pub fn uninstall_appimage(
    paths: &KansoAppImagePaths,
    query: &str,
) -> Result<UninstallReport, String> {
    let record = find_integrated_by_query(paths, query)
        .ok_or_else(|| format!("no Kanso-integrated AppImage matching '{query}' was found"))?;
    uninstall_record(paths, &record)
}

pub fn uninstall_record(
    paths: &KansoAppImagePaths,
    record: &IntegratedAppSummary,
) -> Result<UninstallReport, String> {
    let apps_dir = paths.applications_storage_dir();
    let desktop_dir = paths.desktop_entries_dir();
    let icons_dir = paths.managed_icons_dir();

    // Remove .desktop first so launcher disappears immediately.
    let removed_desktop =
        if remove_if_inside_dir(&record.desktop_path, &desktop_dir).unwrap_or(false) {
            Some(record.desktop_path.clone())
        } else {
            None
        };

    let removed_icon = record
        .icon_path
        .as_ref()
        .filter(|p| remove_if_inside_dir(p, &icons_dir).unwrap_or(false))
        .cloned();

    // Also sweep any leftover icons sharing this app's prefix inside the managed icon dir.
    let prefix = format!("kanso-appimage-{}-", record.id);
    if let Ok(entries) = fs::read_dir(&icons_dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    // Safety guard: only delete the .AppImage binary if it resides inside ~/Applications/.
    let removed_appimage =
        if remove_if_inside_dir(&record.appimage_path, &apps_dir).unwrap_or(false) {
            Some(record.appimage_path.clone())
        } else {
            None
        };

    Ok(UninstallReport {
        id: record.id.clone(),
        name: record.name.clone(),
        removed_desktop,
        removed_icon,
        removed_appimage,
    })
}

/// Removes orphaned `.desktop` entries and extracted icons whose `.AppImage` binary no longer exists.
pub fn prune_orphans(paths: &KansoAppImagePaths) -> PruneReport {
    let mut pruned = Vec::new();
    for item in list_integrated(paths) {
        if !item.binary_exists {
            if let Ok(report) = uninstall_record(paths, &item) {
                pruned.push(report);
            }
        }
    }
    PruneReport { pruned }
}

/// Ensures owner execute permission (`u+x`) permanently on an integrated AppImage file.
pub fn ensure_executable(path: &Path) -> Result<(), String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
    let mut perms = meta.permissions();
    let mode = perms.mode();
    if mode & 0o100 == 0 {
        perms.set_mode(mode | 0o100);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("failed to set executable bit on '{}': {e}", path.display()))?;
    }
    Ok(())
}

/// Launches an integrated AppImage as a detached session process (ensuring `+x` persists).
pub fn spawn_appimage_detached(path: &Path, extra_args: &[String]) -> Result<(), String> {
    ensure_executable(path)?;
    spawn_detached_raw(path, extra_args)
}

/// Launches an unintegrated AppImage once without permanently altering its execute bits.
///
/// Temporarily grants owner execute permission (`u+x`) only across `execve()`, then
/// immediately restores the original mode once `Command::spawn()` completes (synchronized
/// via Rust's internal `O_CLOEXEC` pipe) so double-clicking the file in Thunar continues
/// to open the Kanso AppImage prompt on subsequent launches.
pub fn spawn_appimage_once_detached(path: &Path, extra_args: &[String]) -> Result<(), String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
    let orig_mode = meta.permissions().mode();
    let added_exec = orig_mode & 0o100 == 0;

    if added_exec {
        fs::set_permissions(path, fs::Permissions::from_mode(orig_mode | 0o100)).map_err(|e| {
            format!(
                "failed to temporarily set execute bit on '{}': {e}",
                path.display()
            )
        })?;
    }

    let spawn_res = spawn_detached_raw(path, extra_args);

    if added_exec {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(orig_mode));
    }

    spawn_res
}

fn spawn_detached_raw(path: &Path, extra_args: &[String]) -> Result<(), String> {
    let mut cmd = Command::new(path);
    cmd.args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Place the child in its own session so exiting the MIME handler never sends SIGHUP.
    // SAFETY: `setsid()` is async-signal-safe per POSIX.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    cmd.spawn()
        .map_err(|e| format!("failed to launch '{}': {e}", path.display()))?;
    Ok(())
}

/// Runs headless runtime & installation diagnostics (requires no display server).
pub fn run_health_check(paths: &KansoAppImagePaths) -> HealthCheckReport {
    let fuse2_available = shared_lib_installed(&["libfuse.so.2"]);
    let fuse3_available = shared_lib_installed(&["libfuse3.so."]);
    let unsquashfs_available = binary_on_path("unsquashfs");
    let bsdtar_available = binary_on_path("bsdtar");
    let desktop_handler_installed = KansoAppImagePaths::desktop_handler_installed();
    let thumbnailer_installed = KansoAppImagePaths::thumbnailer_installed();
    let system_mimeapps_installed = KansoAppImagePaths::system_mimeapps_installed();
    let prune_units_installed = KansoAppImagePaths::prune_units_installed();

    let integrated = list_integrated(paths);
    let integrated_count = integrated.len();
    let orphaned_count = integrated.iter().filter(|i| !i.binary_exists).count();

    let ok = fuse2_available && unsquashfs_available;

    HealthCheckReport {
        ok,
        fuse2_available,
        fuse3_available,
        unsquashfs_available,
        bsdtar_available,
        desktop_handler_installed,
        thumbnailer_installed,
        system_mimeapps_installed,
        prune_units_installed,
        desktop_handler_path: DESKTOP_HANDLER_PATH.to_string(),
        thumbnailer_path: THUMBNAILER_PATH.to_string(),
        system_mimeapps_path: SYSTEM_MIMEAPPS_PATH.to_string(),
        prune_path_unit: PRUNE_PATH_UNIT.to_string(),
        prune_service_unit: PRUNE_SERVICE_UNIT.to_string(),
        applications_dir: paths.applications_storage_dir(),
        desktop_entries_dir: paths.desktop_entries_dir(),
        managed_icons_dir: paths.managed_icons_dir(),
        theme_mode: paths.read_theme_mode().as_str().to_string(),
        active_tokens_css: paths.active_tokens_css(),
        integrated_count,
        orphaned_count,
    }
}

fn place_binary(src: &Path, dest: &Path, move_source: bool) -> Result<(), String> {
    if let (Ok(cs), Ok(cd)) = (fs::canonicalize(src), fs::canonicalize(dest)) {
        if cs == cd {
            return Ok(());
        }
    }

    if move_source {
        if fs::rename(src, dest).is_ok() {
            return Ok(());
        }
        // Cross-filesystem move fallback: copy to staging file in dest dir, atomic rename, remove src.
        copy_atomic(src, dest)?;
        fs::remove_file(src).map_err(|e| {
            format!(
                "copied to '{}' but failed to remove original '{}': {e}",
                dest.display(),
                src.display()
            )
        })?;
        Ok(())
    } else {
        copy_atomic(src, dest)
    }
}

fn copy_atomic(src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("destination '{}' has no parent directory", dest.display()))?;
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "app.AppImage".to_string());
    let tmp = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    if let Err(e) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to copy '{}' to '{}': {e}",
            src.display(),
            tmp.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to finalize '{}' -> '{}': {e}",
            tmp.display(),
            dest.display()
        ));
    }
    Ok(())
}

fn write_file_atomic(dest: &Path, data: &[u8]) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("destination '{}' has no parent directory", dest.display()))?;
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    if let Err(e) = fs::write(&tmp, data) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to write temporary file '{}': {e}",
            tmp.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to commit '{}' -> '{}': {e}",
            tmp.display(),
            dest.display()
        ));
    }
    Ok(())
}

fn remove_if_inside_dir(target: &Path, allowed_root: &Path) -> Result<bool, String> {
    if !target.exists() && !target.is_symlink() {
        return Ok(false);
    }
    let Ok(canon_root) = fs::canonicalize(allowed_root) else {
        return Ok(false);
    };
    let parent = target.parent().unwrap_or(target);
    let Ok(canon_parent) = fs::canonicalize(parent) else {
        return Ok(false);
    };
    if !canon_parent.starts_with(&canon_root) {
        return Ok(false);
    }
    fs::remove_file(target).map_err(|e| format!("failed to remove '{}': {e}", target.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::binary_on_path;
    use std::fs::File;
    use std::io::Write;
    use tempfile::TempDir;

    fn create_test_appimage(dir: &Path, filename: &str, name: &str, version: &str) -> PathBuf {
        let appdir = dir.join(format!("appdir-{version}"));
        fs::create_dir_all(&appdir).unwrap();
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        fs::write(appdir.join("note.png"), tiny_png).unwrap();
        std::os::unix::fs::symlink("note.png", appdir.join(".DirIcon")).unwrap();
        fs::write(
            appdir.join("notes.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=notes %U\nIcon=note\nCategories=Office;\nX-AppImage-Version={version}\n"
            ),
        )
        .unwrap();

        let sqfs = dir.join(format!("payload-{version}.sqfs"));
        let st = Command::new("mksquashfs")
            .arg(&appdir)
            .arg(&sqfs)
            .arg("-quiet")
            .arg("-noappend")
            .status()
            .unwrap();
        assert!(st.success());

        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[6] = 1;
        elf[8..11].copy_from_slice(&[0x41, 0x49, 0x02]);
        elf[40..48].copy_from_slice(&64u64.to_le_bytes());
        elf[58..60].copy_from_slice(&64u16.to_le_bytes());

        let out_path = dir.join(filename);
        let mut f = File::create(&out_path).unwrap();
        f.write_all(&elf).unwrap();
        f.write_all(&fs::read(&sqfs).unwrap()).unwrap();
        f.flush().unwrap();
        out_path
    }

    #[test]
    fn full_install_update_prune_and_uninstall_lifecycle() {
        if !binary_on_path("mksquashfs") || !binary_on_path("unsquashfs") {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let downloads = tmp.path().join("downloads");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&downloads).unwrap();
        let paths = KansoAppImagePaths::from_home(home);

        // 1. Install v1.0 (move from downloads)
        let v1_dl = create_test_appimage(&downloads, "Notes-1.0.AppImage", "Notes", "1.0");
        let rep1 = install_appimage(&paths, &v1_dl, InstallOptions { move_source: true }).unwrap();
        assert!(!v1_dl.exists(), "source should be moved");
        assert!(rep1.appimage_path.is_file());
        assert!(rep1.desktop_path.is_file());
        assert!(rep1.icon_path.as_ref().unwrap().is_file());
        assert!(!rep1.updated_existing);

        // Executable bit must be set
        let mode = fs::metadata(&rep1.appimage_path)
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o100, 0);

        // Listed cleanly
        let listed = list_integrated(&paths);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, rep1.id);
        assert!(listed[0].binary_exists);

        // 2. Upgrade to v2.0 (copy mode) — must keep same deterministic ID and remove old v1.0 binary!
        let v2_dl = create_test_appimage(&downloads, "Notes-2.0.AppImage", "Notes", "2.0");
        let rep2 = install_appimage(&paths, &v2_dl, InstallOptions { move_source: false }).unwrap();
        assert!(v2_dl.exists(), "copy mode preserves download");
        assert_eq!(rep2.id, rep1.id, "upgrade preserves pinned desktop ID");
        assert!(rep2.updated_existing);
        assert!(
            !rep1.appimage_path.exists(),
            "superseded v1.0 binary removed"
        );
        assert!(rep2.appimage_path.is_file());

        // 3. Simulate manual delete from ~/Applications in Thunar -> prune cleans up desktop + icon
        fs::remove_file(&rep2.appimage_path).unwrap();
        let pruned = prune_orphans(&paths);
        assert_eq!(pruned.pruned.len(), 1);
        assert!(!rep2.desktop_path.exists());
        assert!(!rep2.icon_path.as_ref().unwrap().exists());
        assert!(list_integrated(&paths).is_empty());

        // 4. Re-install and explicitly uninstall by ID
        let rep3 = install_appimage(&paths, &v2_dl, InstallOptions { move_source: false }).unwrap();
        let uninst = uninstall_appimage(&paths, &rep3.id).unwrap();
        assert_eq!(uninst.id, rep3.id);
        assert!(!rep3.appimage_path.exists());
        assert!(!rep3.desktop_path.exists());
        assert!(!rep3.icon_path.as_ref().unwrap().exists());
    }

    #[test]
    fn run_once_executes_and_restores_non_executable_permissions() {
        let tmp = TempDir::new().unwrap();
        let bin_copy = tmp.path().join("OneShot.AppImage");
        fs::copy("/usr/bin/true", &bin_copy).unwrap();
        fs::set_permissions(&bin_copy, fs::Permissions::from_mode(0o644)).unwrap();

        spawn_appimage_once_detached(&bin_copy, &[]).unwrap();

        let mode_after = fs::metadata(&bin_copy).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode_after, 0o644,
            "Run Once must restore original non-executable mode so Thunar prompts again"
        );
    }
}
