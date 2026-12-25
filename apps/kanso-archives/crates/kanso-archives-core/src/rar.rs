//! Stream decoded data only. The decoder never gets a destination path.
//! See LICENSE-unrar-rs, distributed with the package.
//!
//! UnRAR source code may be used in any software to handle
//! RAR archives without limitations free of charge, but cannot be
//! used to develop RAR (WinRAR) compatible archiver and to
//! re-create RAR compression algorithm, which is proprietary.
//! Distribution of modified UnRAR source code in separate form
//! or as a part of other software is permitted, provided that
//! full text of this paragraph, starting from "UnRAR source code"
//! words, is included in license, or in documentation if license
//! is not available, and in source code comments of resulting package.
use super::*;
use unrar_rs::RarArchive;

fn part(path: &Path, index: usize) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".rar") {
        if let Some(pos) = lower.rfind(".part") {
            let digits = &name[pos + 5..name.len() - 4];
            if !digits.is_empty() && digits.len() <= 8 && digits.bytes().all(|c| c.is_ascii_digit())
            {
                return Some(path.with_file_name(format!(
                    "{}{:0width$}{}",
                    &name[..pos + 5],
                    index + 1,
                    &name[name.len() - 4..],
                    width = digits.len()
                )));
            }
        }
    }
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("rar")
        || (ext.len() == 3
            && matches!(ext.as_bytes()[0], b'r' | b'R')
            && ext.as_bytes()[1..].iter().all(u8::is_ascii_digit))
    {
        let upper = ext.starts_with('R');
        if index == 0 && ext.eq_ignore_ascii_case("rar") {
            return Some(path.to_owned());
        }
        if index == 0 {
            return Some(path.with_extension(if upper { "RAR" } else { "rar" }));
        }
        if index > 100 {
            return None;
        }
        return Some(path.with_extension(format!(
            "{}{:02}",
            if upper { 'R' } else { 'r' },
            index - 1
        )));
    }
    None
}
pub(super) fn first(path: &Path) -> Option<PathBuf> {
    part(path, 0)
}
pub(super) fn open(path: &Path, pw: &str, job: &Job) -> Result<(RarArchive, Vec<Item>, u64)> {
    let file = input_file(path)?;
    let mut packed = file.metadata()?.len();
    let mut archive = if pw.is_empty() {
        RarArchive::open(file)
    } else {
        RarArchive::open_with_password(file, pw)
    }
    .context("Cannot open RAR. Check the password and first volume")?;
    let mut index = 1;
    while archive.more_volumes() {
        job.check()?;
        ensure!(index < 4096, "Too many RAR parts");
        let next = part(path, index).context("Unsupported RAR volume name")?;
        let file = input_file(&next)
            .with_context(|| format!("Missing or unreadable RAR volume {}", next.display()))?;
        packed = packed
            .checked_add(file.metadata()?.len())
            .context("RAR size overflow")?;
        archive
            .add_volume(index, Box::new(file))
            .with_context(|| format!("Invalid volume {}", next.display()))?;
        ensure!(archive.has_volume(index), "RAR volumes out of order");
        index += 1;
    }
    ensure!(archive.len() <= MAX_ENTRIES, "Too many RAR entries");
    let mut names = 0;
    let mut items = Vec::new();
    for m in archive.entries() {
        job.check()?;
        names += m.raw_name.len();
        ensure!(names <= MAX_NAMES, "Too many long names");
        let path = relative(Path::new(&m.raw_name.replace('\\', "/")))?;
        ensure!(!path.as_os_str().is_empty(), "Missing RAR entry name");
        let mode = m.attributes.unix_mode();
        items.push(Item {
            block: None,
            path,
            dir: m.is_directory,
            size: m.unpacked_size,
            packed: Some(m.compressed_size),
            encrypted: m.is_encrypted,
            modified: m
                .mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |t| t.as_secs() as i64),
            executable: mode & libc::S_IFMT == libc::S_IFREG && mode & 0o100 != 0,
            blocked: m.is_symlink
                || m.is_hardlink
                || m.is_file_copy
                || m.link_target.is_some()
                || !matches!(mode & libc::S_IFMT, 0 | libc::S_IFDIR | libc::S_IFREG),
        });
    }
    Ok((archive, items, packed))
}
