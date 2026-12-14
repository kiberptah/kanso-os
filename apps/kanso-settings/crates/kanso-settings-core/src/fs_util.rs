use std::fs;
use std::io;
use std::path::Path;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically writes raw bytes to `path` via a sibling temporary file + rename.
pub fn write_atomic_bytes(path: &Path, content: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("kanso-tmp");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.kanso-tmp.{}.{seq}", process::id()));

    fs::write(&tmp_path, content)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// Atomically writes UTF-8 content to `path` via a sibling temporary file + rename.
///
/// Wayfire watches `~/.config` with `IN_MOVED_TO` and `IN_CLOSE_WRITE`, so an atomic
/// rename triggers a clean live reload without risking partial-file reads.
pub fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    write_atomic_bytes(path, content.as_bytes())
}

/// Plans or applies a file write, returning a concise human-readable action entry.
/// Skips redundant writes when the existing file already matches `content` byte-for-byte
/// so live config watchers (such as Wayfire `inotify`) are not needlessly triggered.
pub fn write_or_plan(path: &Path, content: &str, dry_run: bool) -> io::Result<String> {
    if dry_run {
        Ok(format!("[DRY-RUN] write {}", path.display()))
    } else if fs::read_to_string(path).ok().as_deref() == Some(content) {
        Ok(format!("[UNCHANGED] {}", path.display()))
    } else {
        write_atomic(path, content)?;
        Ok(format!("[UPDATED] {}", path.display()))
    }
}
