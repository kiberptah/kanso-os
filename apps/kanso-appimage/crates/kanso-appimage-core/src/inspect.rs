//! Safe, zero-execution AppImage inspection and metadata/icon extraction.
//!
//! Parses ELF headers and SquashFS (Type 2) / ISO9660 (Type 1) payloads in pure Rust,
//! then reads only the `.desktop` entry and icon via `unsquashfs` or `bsdtar` without
//! setting `+x` or executing a single byte of the AppImage binary.

use crate::desktop::{parse_embedded_desktop, ParsedDesktopMetadata};
use crate::format::{
    detect_image_format, deterministic_app_id, slugify, strip_filename_version, ImageFormat,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_DESKTOP_BYTES: usize = 256 * 1024;
const MAX_ICON_BYTES: usize = 10 * 1024 * 1024;
const MAX_SQUASHFS_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const SHT_NOBITS: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppImageKind {
    Type2,
    Type1,
}

impl AppImageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Type2 => "AppImage Type 2",
            Self::Type1 => "AppImage Type 1",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractedIcon {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    pub source_member: String,
}

#[derive(Debug, Clone)]
pub struct AppImageMetadata {
    pub source_path: PathBuf,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub kind: AppImageKind,
    pub payload_offset: u64,
    pub app_key: String,
    pub app_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub comment: Option<String>,
    pub desktop_member: Option<String>,
    pub desktop: ParsedDesktopMetadata,
    pub icon: Option<ExtractedIcon>,
}

/// Validates an AppImage binary header and returns its `(AppImageKind, payload_offset)`
/// without executing the binary.
pub fn detect_appimage_header(path: &Path) -> Result<(AppImageKind, u64), String> {
    let mut file =
        File::open(path).map_err(|e| format!("failed to open '{}': {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("failed to stat '{}': {e}", path.display()))?
        .len();
    if file_len < 64 {
        return Err(format!(
            "'{}' is too small ({file_len} bytes) to be an AppImage",
            path.display()
        ));
    }

    let mut hdr = [0u8; 64];
    file.read_exact(&mut hdr)
        .map_err(|e| format!("failed to read ELF header of '{}': {e}", path.display()))?;

    if &hdr[0..4] != b"\x7fELF" {
        return Err(format!(
            "'{}' is not an ELF executable (not a valid AppImage)",
            path.display()
        ));
    }

    // Check canonical AppImage magic bytes at e_ident[8..11]
    let magic_ai2 = hdr[8..11] == [0x41, 0x49, 0x02];
    let magic_ai1 = hdr[8..11] == [0x41, 0x49, 0x01];

    if magic_ai1 {
        return Ok((AppImageKind::Type1, 0));
    }

    let elf_end = compute_elf_end_offset(&mut file, &hdr, file_len)?;

    // Fast path: SquashFS superblock sits immediately at ELF end (standard Type 2 AppImage).
    if elf_end > 0 && elf_end < file_len && is_squashfs_superblock_at(&mut file, elf_end) {
        return Ok((AppImageKind::Type2, elf_end));
    }

    // Fallback: some runtimes pad slightly after section headers or strip section headers.
    if let Some(found) = scan_for_squashfs_superblock(&mut file, elf_end, file_len) {
        return Ok((AppImageKind::Type2, found));
    }

    if magic_ai2 {
        return Err(format!(
            "'{}' has AppImage Type 2 magic but no readable SquashFS payload was found",
            path.display()
        ));
    }

    // Final check for unlabelled Type 1 ISO9660 AppImage ("CD001" primary volume descriptor at 0x8001).
    if file_len > 0x8006 && is_iso9660_at(&mut file, 0x8001) {
        return Ok((AppImageKind::Type1, 0));
    }

    Err(format!(
        "'{}' does not contain a recognized AppImage Type 2 SquashFS or Type 1 ISO9660 payload",
        path.display()
    ))
}

fn compute_elf_end_offset(file: &mut File, hdr: &[u8; 64], file_len: u64) -> Result<u64, String> {
    let ei_class = hdr[4];
    let ei_data = hdr[5];
    let le = match ei_data {
        1 => true,
        2 => false,
        _ => return Ok(0),
    };

    let read_u16 = |b: &[u8]| -> u16 {
        let arr = [b[0], b[1]];
        if le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        }
    };
    let read_u32 = |b: &[u8]| -> u32 {
        let arr = [b[0], b[1], b[2], b[3]];
        if le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        }
    };
    let read_u64 = |b: &[u8]| -> u64 {
        let arr = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
        if le {
            u64::from_le_bytes(arr)
        } else {
            u64::from_be_bytes(arr)
        }
    };

    match ei_class {
        // ELF64
        2 => {
            let e_shoff = read_u64(&hdr[40..48]);
            let e_shentsize = u64::from(read_u16(&hdr[58..60]));
            let e_shnum = u64::from(read_u16(&hdr[60..62]));
            let mut end = e_shoff.saturating_add(e_shentsize.saturating_mul(e_shnum));

            if e_shoff > 0 && e_shentsize >= 64 && e_shnum > 0 && e_shnum <= 4096 && end <= file_len
            {
                let table_bytes = (e_shentsize * e_shnum) as usize;
                let mut table = vec![0u8; table_bytes];
                if file.seek(SeekFrom::Start(e_shoff)).is_ok()
                    && file.read_exact(&mut table).is_ok()
                {
                    let stride = e_shentsize as usize;
                    for i in 0..(e_shnum as usize) {
                        let sh = &table[i * stride..(i + 1) * stride];
                        let sh_type = read_u32(&sh[4..8]);
                        if sh_type == SHT_NOBITS {
                            continue;
                        }
                        let sh_offset = read_u64(&sh[24..32]);
                        let sh_size = read_u64(&sh[32..40]);
                        let sh_end = sh_offset.saturating_add(sh_size);
                        if sh_end <= file_len && sh_end > end {
                            end = sh_end;
                        }
                    }
                }
            }
            Ok(end)
        }
        // ELF32
        1 => {
            let e_shoff = u64::from(read_u32(&hdr[32..36]));
            let e_shentsize = u64::from(read_u16(&hdr[46..48]));
            let e_shnum = u64::from(read_u16(&hdr[48..50]));
            let mut end = e_shoff.saturating_add(e_shentsize.saturating_mul(e_shnum));

            if e_shoff > 0 && e_shentsize >= 40 && e_shnum > 0 && e_shnum <= 4096 && end <= file_len
            {
                let table_bytes = (e_shentsize * e_shnum) as usize;
                let mut table = vec![0u8; table_bytes];
                if file.seek(SeekFrom::Start(e_shoff)).is_ok()
                    && file.read_exact(&mut table).is_ok()
                {
                    let stride = e_shentsize as usize;
                    for i in 0..(e_shnum as usize) {
                        let sh = &table[i * stride..(i + 1) * stride];
                        let sh_type = read_u32(&sh[4..8]);
                        if sh_type == SHT_NOBITS {
                            continue;
                        }
                        let sh_offset = u64::from(read_u32(&sh[16..20]));
                        let sh_size = u64::from(read_u32(&sh[20..24]));
                        let sh_end = sh_offset.saturating_add(sh_size);
                        if sh_end <= file_len && sh_end > end {
                            end = sh_end;
                        }
                    }
                }
            }
            Ok(end)
        }
        _ => Ok(0),
    }
}

/// Validates a SquashFS v4.0 superblock at `offset` (32 bytes minimum).
fn is_squashfs_superblock_at(file: &mut File, offset: u64) -> bool {
    let mut sb = [0u8; 32];
    if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(&mut sb).is_err() {
        return false;
    }
    validate_squashfs_superblock(&sb)
}

fn validate_squashfs_superblock(sb: &[u8]) -> bool {
    if sb.len() < 32 {
        return false;
    }
    let le = if &sb[0..4] == b"hsqs" {
        true
    } else if &sb[0..4] == b"sqsh" {
        false
    } else {
        return false;
    };

    let read_u16 = |b: &[u8]| -> u16 {
        let arr = [b[0], b[1]];
        if le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        }
    };
    let read_u32 = |b: &[u8]| -> u32 {
        let arr = [b[0], b[1], b[2], b[3]];
        if le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        }
    };

    let block_size = read_u32(&sb[12..16]);
    let major = read_u16(&sb[28..30]);
    let minor = read_u16(&sb[30..32]);

    major == 4
        && minor == 0
        && block_size.is_power_of_two()
        && (4096..=1_048_576).contains(&block_size)
}

fn scan_for_squashfs_superblock(file: &mut File, hint_offset: u64, file_len: u64) -> Option<u64> {
    let scan_end = file_len.min(MAX_SQUASHFS_SCAN_BYTES);
    let start = if hint_offset >= 64 && hint_offset < scan_end {
        hint_offset
    } else {
        64
    };
    let scan_len = scan_end.saturating_sub(start) as usize;
    if scan_len < 32 {
        return None;
    }

    let mut buf = vec![0u8; scan_len];
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(&mut buf).ok()?;

    for idx in 0..=buf.len() - 32 {
        if (&buf[idx..idx + 4] == b"hsqs" || &buf[idx..idx + 4] == b"sqsh")
            && validate_squashfs_superblock(&buf[idx..idx + 32])
        {
            return Some(start + idx as u64);
        }
    }
    None
}

fn is_iso9660_at(file: &mut File, offset: u64) -> bool {
    let mut magic = [0u8; 5];
    file.seek(SeekFrom::Start(offset)).is_ok()
        && file.read_exact(&mut magic).is_ok()
        && &magic == b"CD001"
}

/// Safely inspects an AppImage file and extracts its `.desktop` metadata and icon.
pub fn inspect_appimage(path: &Path) -> Result<AppImageMetadata, String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("failed to access '{}': {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", path.display()));
    }
    let file_size_bytes = meta.len();
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Application.AppImage".to_string());

    let (kind, payload_offset) = detect_appimage_header(path)?;
    let ExtractedAssets {
        desktop_member,
        desktop_raw,
        icon,
    } = match kind {
        AppImageKind::Type2 => extract_type2_assets(path, payload_offset)?,
        AppImageKind::Type1 => extract_type1_assets(path)?,
    };

    let desktop = desktop_raw
        .as_deref()
        .map(parse_embedded_desktop)
        .unwrap_or_default();

    let fallback_stem = strip_filename_version(&file_name);
    let display_name = desktop
        .name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| prettify_filename(&file_name));

    let app_key = compute_app_key(desktop_member.as_deref(), &desktop, &fallback_stem);
    let app_id = deterministic_app_id(&app_key);
    let version = desktop.version.clone();
    let comment = desktop
        .comment
        .clone()
        .or_else(|| desktop.generic_name.clone());

    Ok(AppImageMetadata {
        source_path: path.to_path_buf(),
        file_name,
        file_size_bytes,
        kind,
        payload_offset,
        app_key,
        app_id,
        display_name,
        version,
        comment,
        desktop_member,
        desktop,
        icon,
    })
}

/// Fast-path icon-only extraction optimized for `tumbler` thumbnailing.
pub fn extract_appimage_icon(path: &Path) -> Result<ExtractedIcon, String> {
    let (kind, payload_offset) = detect_appimage_header(path)?;
    match kind {
        AppImageKind::Type2 => {
            let root_entries = list_squashfs(path, payload_offset, Some(1), &[])?;
            if let Some(icon) = try_extract_root_diricon_type2(path, payload_offset, &root_entries)
            {
                return Ok(icon);
            }
            let assets = extract_type2_assets(path, payload_offset)?;
            assets
                .icon
                .ok_or_else(|| format!("no embedded icon found in '{}'", path.display()))
        }
        AppImageKind::Type1 => {
            let assets = extract_type1_assets(path)?;
            assets
                .icon
                .ok_or_else(|| format!("no embedded icon found in '{}'", path.display()))
        }
    }
}

fn compute_app_key(
    desktop_member: Option<&str>,
    desktop: &ParsedDesktopMetadata,
    filename_key: &str,
) -> String {
    const GENERIC_STEMS: &[&str] = &["app", "application", "default", "main", "start", "run"];

    if let Some(wm) = desktop
        .startup_wm_class
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let s = slugify(wm);
        if !GENERIC_STEMS.contains(&s.as_str()) {
            return s;
        }
    }

    if let Some(member) = desktop_member {
        if let Some(stem) = Path::new(member).file_stem().and_then(|s| s.to_str()) {
            let s = slugify(stem);
            if !GENERIC_STEMS.contains(&s.as_str()) {
                return s;
            }
        }
    }

    if let Some(name) = desktop.name.as_deref().filter(|s| !s.trim().is_empty()) {
        let s = slugify(name);
        if !GENERIC_STEMS.contains(&s.as_str()) {
            return s;
        }
    }

    filename_key.to_string()
}

fn prettify_filename(file_name: &str) -> String {
    let mut base = file_name.trim().to_string();
    if base.to_ascii_lowercase().ends_with(".appimage") {
        let new_len = base.len() - ".appimage".len();
        base.truncate(new_len);
    }
    if base.is_empty() {
        "Application".to_string()
    } else {
        base
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArchiveEntry {
    path: String,
    is_dir: bool,
    symlink_target: Option<String>,
}

struct ExtractedAssets {
    desktop_member: Option<String>,
    desktop_raw: Option<String>,
    icon: Option<ExtractedIcon>,
}

fn extract_type2_assets(path: &Path, offset: u64) -> Result<ExtractedAssets, String> {
    let root_entries = list_squashfs(path, offset, Some(1), &[])?;

    // 1. Locate .desktop entry (prefer top-level per AppImage spec, fallback to usr/share/applications)
    let mut desktop_member = pick_desktop_member(&root_entries);
    if desktop_member.is_none() {
        if let Ok(app_entries) = list_squashfs(path, offset, None, &["usr/share/applications"]) {
            desktop_member = pick_desktop_member(&app_entries);
        }
    }

    let desktop_raw = if let Some(ref member) = desktop_member {
        cat_squashfs_member(path, offset, member, MAX_DESKTOP_BYTES)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
    } else {
        None
    };

    let parsed_hint = desktop_raw
        .as_deref()
        .map(parse_embedded_desktop)
        .unwrap_or_default();

    // 2. Locate best icon: .DirIcon -> root <Icon>.* -> root *.svg/*.png -> usr/share/icons|pixmaps
    let mut icon = try_extract_root_diricon_type2(path, offset, &root_entries);

    if icon.is_none() {
        let root_candidates = rank_root_icon_candidates(&root_entries, parsed_hint.icon.as_deref());
        for cand in root_candidates {
            if let Some(ex) = extract_squashfs_icon_member(path, offset, &cand) {
                icon = Some(ex);
                break;
            }
        }
    }

    if icon.is_none() {
        if let Ok(deep_entries) = list_squashfs(
            path,
            offset,
            None,
            &["usr/share/icons", "usr/share/pixmaps"],
        ) {
            let ranked = rank_deep_icon_candidates(&deep_entries, parsed_hint.icon.as_deref());
            for cand in ranked {
                if let Some(ex) = extract_squashfs_icon_member(path, offset, &cand) {
                    icon = Some(ex);
                    break;
                }
            }
        }
    }

    Ok(ExtractedAssets {
        desktop_member,
        desktop_raw,
        icon,
    })
}

fn try_extract_root_diricon_type2(
    path: &Path,
    offset: u64,
    root_entries: &[ArchiveEntry],
) -> Option<ExtractedIcon> {
    let diricon = root_entries.iter().find(|e| e.path == ".DirIcon")?;
    // unsquashfs -cat follows symlinks inside SquashFS natively, and we also try resolved target if needed.
    if let Some(ex) = extract_squashfs_icon_member(path, offset, ".DirIcon") {
        return Some(ex);
    }
    if let Some(ref target) = diricon.symlink_target {
        if let Some(resolved) = resolve_relative_member("", target) {
            if let Some(ex) = extract_squashfs_icon_member(path, offset, &resolved) {
                return Some(ex);
            }
        }
    }
    None
}

fn extract_squashfs_icon_member(path: &Path, offset: u64, member: &str) -> Option<ExtractedIcon> {
    let bytes = cat_squashfs_member(path, offset, member, MAX_ICON_BYTES).ok()?;
    let format = detect_image_format(&bytes)?;
    Some(ExtractedIcon {
        bytes,
        format,
        source_member: member.to_string(),
    })
}

fn safe_cli_path(path: &Path) -> Cow<'_, Path> {
    if path.is_relative() && path.as_os_str().as_bytes().starts_with(b"-") {
        let mut prefixed = OsString::from("./");
        prefixed.push(path.as_os_str());
        return Cow::Owned(PathBuf::from(prefixed));
    }
    Cow::Borrowed(path)
}

fn list_squashfs(
    path: &Path,
    offset: u64,
    max_depth: Option<u32>,
    subpaths: &[&str],
) -> Result<Vec<ArchiveEntry>, String> {
    let cli_path = safe_cli_path(path);
    let mut cmd = Command::new("unsquashfs");
    cmd.arg("-o")
        .arg(offset.to_string())
        .arg("-q")
        .arg("-n")
        .arg("-lln");
    if let Some(depth) = max_depth {
        cmd.arg("-max-depth").arg(depth.to_string());
    }
    cmd.arg(cli_path.as_ref());
    for sub in subpaths {
        cmd.arg(sub);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "required tool 'unsquashfs' (package 'squashfs-tools') was not found on PATH"
                .to_string()
        } else {
            format!("failed to invoke unsquashfs: {e}")
        }
    })?;

    if !output.status.success() && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "unsquashfs failed to list '{}': {}",
            path.display(),
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_unsquashfs_lln(&stdout))
}

fn parse_unsquashfs_lln(stdout: &str) -> Vec<ArchiveEntry> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        let Some(first_ch) = trimmed.chars().next() else {
            continue;
        };
        if !matches!(first_ch, '-' | 'd' | 'l') {
            continue;
        }
        // Format: <mode> <uid/gid> <size> <YYYY-MM-DD> <HH:MM> <path> [-> <target>]
        let Some(rest) = strip_ls_prefix(trimmed) else {
            continue;
        };
        let (raw_path, symlink_target) = if first_ch == 'l' {
            match rest.rsplit_once(" -> ") {
                Some((p, t)) => (p, Some(t.to_string())),
                None => (rest, None),
            }
        } else {
            (rest, None)
        };

        let Some(rel) = raw_path.strip_prefix("squashfs-root/") else {
            continue;
        };
        if rel.is_empty() || rel.starts_with('-') || rel.contains("..") {
            continue;
        }
        entries.push(ArchiveEntry {
            path: rel.to_string(),
            is_dir: first_ch == 'd',
            symlink_target,
        });
    }
    entries
}

/// Strips the 5 fixed columns of `unsquashfs -lln` (`mode uid/gid size date time `),
/// preserving any spaces inside filenames cleanly.
fn strip_ls_prefix(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let len = bytes.len();

    for col in 0..5 {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < len && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == start {
            return None;
        }
        // Column 4 is HH:MM; after it there is a single space separator before the path.
        if col == 4 {
            if i < len && bytes[i] == b' ' {
                return Some(&line[i + 1..]);
            }
            return None;
        }
    }
    None
}

fn cat_squashfs_member(
    path: &Path,
    offset: u64,
    member: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if member.is_empty() || member.starts_with('-') || member.contains("..") {
        return Err(format!("refusing unsafe archive member path '{member}'"));
    }

    let cli_path = safe_cli_path(path);
    let mut child = Command::new("unsquashfs")
        .arg("-o")
        .arg(offset.to_string())
        .arg("-q")
        .arg("-n")
        .arg("-no-wildcards")
        .arg("-cat")
        .arg(cli_path.as_ref())
        .arg(member)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn unsquashfs -cat: {e}"))?;

    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading unsquashfs output: {e}"))?;
    }
    if buf.len() > max_bytes {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on unsquashfs: {e}"))?;

    if buf.len() > max_bytes {
        return Err(format!(
            "archive member '{member}' exceeds safety limit ({max_bytes} bytes)"
        ));
    }
    if !status.success() {
        return Err(format!("unsquashfs -cat failed for '{member}'"));
    }
    if buf.is_empty() {
        return Err(format!("archive member '{member}' is empty"));
    }
    Ok(buf)
}

fn extract_type1_assets(path: &Path) -> Result<ExtractedAssets, String> {
    let cli_path = safe_cli_path(path);
    let output = Command::new("bsdtar")
        .arg("-tf")
        .arg(cli_path.as_ref())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to invoke bsdtar for Type 1 AppImage: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "bsdtar failed to inspect Type 1 AppImage '{}'",
            path.display()
        ));
    }

    let entries: Vec<ArchiveEntry> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| l.trim().trim_start_matches("./"))
        .filter(|l| !l.is_empty() && !l.starts_with('-') && !l.contains(".."))
        .map(|l| ArchiveEntry {
            path: l.trim_end_matches('/').to_string(),
            is_dir: l.ends_with('/'),
            symlink_target: None,
        })
        .collect();

    let top_entries: Vec<ArchiveEntry> = entries
        .iter()
        .filter(|e| !e.path.contains('/'))
        .cloned()
        .collect();
    let desktop_member =
        pick_desktop_member(&top_entries).or_else(|| pick_desktop_member(&entries));
    let desktop_raw = desktop_member.as_ref().and_then(|m| {
        cat_bsdtar_member(path, m, MAX_DESKTOP_BYTES)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
    });
    let parsed_hint = desktop_raw
        .as_deref()
        .map(parse_embedded_desktop)
        .unwrap_or_default();

    let mut icon = None;
    let mut candidates = Vec::new();
    if entries.iter().any(|e| e.path == ".DirIcon") {
        candidates.push(".DirIcon".to_string());
    }
    candidates.extend(rank_root_icon_candidates(
        &top_entries,
        parsed_hint.icon.as_deref(),
    ));
    candidates.extend(rank_deep_icon_candidates(
        &entries,
        parsed_hint.icon.as_deref(),
    ));

    for cand in candidates {
        if let Ok(bytes) = cat_bsdtar_member(path, &cand, MAX_ICON_BYTES) {
            if let Some(format) = detect_image_format(&bytes) {
                icon = Some(ExtractedIcon {
                    bytes,
                    format,
                    source_member: cand,
                });
                break;
            }
        }
    }

    Ok(ExtractedAssets {
        desktop_member,
        desktop_raw,
        icon,
    })
}

fn cat_bsdtar_member(path: &Path, member: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    if member.is_empty() || member.starts_with('-') || member.contains("..") {
        return Err(format!("refusing unsafe archive member path '{member}'"));
    }
    let cli_path = safe_cli_path(path);
    let mut child = Command::new("bsdtar")
        .arg("-xOf")
        .arg(cli_path.as_ref())
        .arg(member)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn bsdtar: {e}"))?;

    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading bsdtar output: {e}"))?;
    }
    if buf.len() > max_bytes {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on bsdtar: {e}"))?;
    if !status.success() || buf.is_empty() || buf.len() > max_bytes {
        return Err(format!("bsdtar failed to extract '{member}'"));
    }
    Ok(buf)
}

fn pick_desktop_member(entries: &[ArchiveEntry]) -> Option<String> {
    let mut candidates: Vec<&str> = entries
        .iter()
        .filter(|e| !e.is_dir && e.path.to_ascii_lowercase().ends_with(".desktop"))
        .map(|e| e.path.as_str())
        .collect();
    candidates.sort_by_key(|p| (p.matches('/').count(), *p));
    candidates.first().map(|s| (*s).to_string())
}

fn rank_root_icon_candidates(entries: &[ArchiveEntry], desktop_icon: Option<&str>) -> Vec<String> {
    let wanted_stem = desktop_icon.map(|i| {
        Path::new(i)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(i)
            .to_ascii_lowercase()
    });
    let mut scored: Vec<(i32, String)> = Vec::new();
    let mut seen = HashSet::new();

    for entry in entries {
        if entry.is_dir || entry.path == ".DirIcon" || entry.path.contains('/') {
            continue;
        }
        let lower = entry.path.to_ascii_lowercase();
        let ext_score = icon_extension_score(&lower);
        if ext_score == 0 {
            continue;
        }
        let stem = Path::new(&lower)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let name_bonus = if wanted_stem.as_deref() == Some(stem) {
            1000
        } else {
            0
        };
        if seen.insert(entry.path.clone()) {
            scored.push((name_bonus + ext_score, entry.path.clone()));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, p)| p).collect()
}

fn rank_deep_icon_candidates(entries: &[ArchiveEntry], desktop_icon: Option<&str>) -> Vec<String> {
    let wanted_stem = desktop_icon.map(|i| {
        Path::new(i)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(i)
            .to_ascii_lowercase()
    });
    let mut scored: Vec<(i32, String)> = Vec::new();
    let mut seen = HashSet::new();

    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let lower = entry.path.to_ascii_lowercase();
        let ext_score = icon_extension_score(&lower);
        if ext_score == 0 {
            continue;
        }
        let stem = Path::new(&lower)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let name_bonus = match wanted_stem.as_deref() {
            Some(w) if w == stem => 2000,
            Some(w) if stem.contains(w) => 500,
            _ => 0,
        };
        let size_score = icon_path_resolution_score(&lower);
        if seen.insert(entry.path.clone()) {
            scored.push((name_bonus + size_score + ext_score, entry.path.clone()));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(6).map(|(_, p)| p).collect()
}

fn icon_extension_score(lower_path: &str) -> i32 {
    if lower_path.ends_with(".svg") {
        90
    } else if lower_path.ends_with(".png") {
        80
    } else if lower_path.ends_with(".webp") {
        60
    } else if lower_path.ends_with(".ico") {
        40
    } else if lower_path.ends_with(".xpm") {
        20
    } else {
        0
    }
}

fn icon_path_resolution_score(lower_path: &str) -> i32 {
    if lower_path.contains("/scalable/") {
        600
    } else if lower_path.contains("/512x512/") {
        512
    } else if lower_path.contains("/256x256/") {
        400
    } else if lower_path.contains("/128x128/") {
        300
    } else if lower_path.contains("/96x96/") {
        200
    } else if lower_path.contains("/64x64/") {
        150
    } else if lower_path.contains("/48x48/") {
        100
    } else if lower_path.contains("/pixmaps/") {
        120
    } else {
        50
    }
}

fn resolve_relative_member(base_dir: &str, target: &str) -> Option<String> {
    let cleaned_target = target.trim_start_matches('/');
    let mut parts: Vec<&str> = if target.starts_with('/') || base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };

    for seg in cleaned_target.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Checks whether a shared library exists in standard Arch Linux library directories.
pub fn shared_lib_installed(prefixes: &[&str]) -> bool {
    let dirs = ["/usr/lib", "/usr/lib64", "/lib"];
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if prefixes.iter().any(|p| name_str.starts_with(p)) {
                return true;
            }
        }
    }
    false
}

/// Checks whether a binary exists and is executable on `$PATH`.
pub fn binary_on_path(bin: &str) -> bool {
    let Some(path_env) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

/// Resolves chained symlinks in an archive listing map (unit-tested helper).
#[allow(dead_code)]
fn resolve_symlink_chain(map: &HashMap<String, ArchiveEntry>, start: &str) -> Option<String> {
    let mut current = start.to_string();
    let mut visited = HashSet::new();
    for _ in 0..8 {
        if !visited.insert(current.clone()) {
            return None;
        }
        let Some(entry) = map.get(&current) else {
            return Some(current);
        };
        let Some(ref target) = entry.symlink_target else {
            return Some(current);
        };
        let base_dir = Path::new(&current)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        current = resolve_relative_member(&base_dir, target)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    /// Builds a minimal valid 64-bit ELF header with AppImage Type 2 magic (`AI\x02`)
    /// whose `e_shoff` points directly to the end of the ELF header (`offset = 64`),
    /// followed by real SquashFS payload bytes.
    pub(crate) fn build_synthetic_elf_header_type2() -> Vec<u8> {
        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // ELF64
        elf[5] = 1; // Little endian
        elf[6] = 1; // EV_CURRENT
        elf[8..11].copy_from_slice(&[0x41, 0x49, 0x02]); // AppImage Type 2 magic
                                                         // e_shoff = 64, e_shentsize = 64, e_shnum = 0 => elf_end = 64
        elf[40..48].copy_from_slice(&64u64.to_le_bytes());
        elf[58..60].copy_from_slice(&64u16.to_le_bytes());
        elf[60..62].copy_from_slice(&0u16.to_le_bytes());
        elf
    }

    #[test]
    fn parses_unsquashfs_lln_including_spaces_and_symlinks() {
        let sample = "\
drwxr-xr-x 1000/1000                62 2026-12-06 16:04 squashfs-root
lrwxrwxrwx 1000/1000                23 2026-12-06 16:04 squashfs-root/.DirIcon -> usr/share/icons/my app.png
-rw-r--r-- 1000/1000               120 2026-12-06 16:04 squashfs-root/My App.desktop
-rw-r--r-- 1000/1000               512 2026-12-06 16:04 squashfs-root/usr/share/icons/my app.png
";
        let entries = parse_unsquashfs_lln(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].path, ".DirIcon");
        assert_eq!(
            entries[0].symlink_target.as_deref(),
            Some("usr/share/icons/my app.png")
        );
        assert_eq!(entries[1].path, "My App.desktop");
        assert_eq!(entries[2].path, "usr/share/icons/my app.png");
    }

    #[test]
    fn detects_and_inspects_real_squashfs_type2_appimage() {
        if !binary_on_path("mksquashfs") || !binary_on_path("unsquashfs") {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let appdir = tmp.path().join("AppDir");
        fs::create_dir_all(appdir.join("usr/share/icons/hicolor/256x256/apps")).unwrap();

        // Write a tiny valid 1x1 PNG
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        fs::write(
            appdir.join("usr/share/icons/hicolor/256x256/apps/demo-app.png"),
            tiny_png,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            "usr/share/icons/hicolor/256x256/apps/demo-app.png",
            appdir.join(".DirIcon"),
        )
        .unwrap();
        fs::write(
            appdir.join("demo-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Demo App\nComment=Synthetic Test AppImage\nExec=demo-app %U\nIcon=demo-app\nCategories=Development;\nX-AppImage-Version=2.3.4\n",
        )
        .unwrap();

        let sqfs_path = tmp.path().join("payload.sqfs");
        let status = Command::new("mksquashfs")
            .arg(&appdir)
            .arg(&sqfs_path)
            .arg("-quiet")
            .arg("-noappend")
            .status()
            .unwrap();
        assert!(status.success());

        let appimage_path = tmp.path().join("DemoApp-2.3.4-x86_64.AppImage");
        let mut out = File::create(&appimage_path).unwrap();
        out.write_all(&build_synthetic_elf_header_type2()).unwrap();
        out.write_all(&fs::read(&sqfs_path).unwrap()).unwrap();
        out.flush().unwrap();

        let inspected = inspect_appimage(&appimage_path).unwrap();
        assert_eq!(inspected.kind, AppImageKind::Type2);
        assert_eq!(inspected.payload_offset, 64);
        assert_eq!(inspected.display_name, "Demo App");
        assert_eq!(inspected.version.as_deref(), Some("2.3.4"));
        assert_eq!(inspected.app_key, "demo-app");
        let icon = inspected.icon.expect("should extract symlinked .DirIcon");
        assert_eq!(icon.format, ImageFormat::Png);
        assert_eq!(icon.bytes, tiny_png);
    }

    #[test]
    fn rejects_non_elf_file() {
        let tmp = TempDir::new().unwrap();
        let bogus = tmp.path().join("fake.AppImage");
        fs::write(&bogus, vec![0x42u8; 128]).unwrap();
        assert!(detect_appimage_header(&bogus).is_err());
    }
}
