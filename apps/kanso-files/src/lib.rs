//! User-file operations shared by headless Kanso cores.

use gio::prelude::FileExt;
use rustix::fs::{renameat_with, RenameFlags, CWD};
use std::io;
use std::path::{Path, PathBuf};

/// A failed Trash operation must never fall back to permanent removal.
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    gio::File::for_path(path)
        .trash(gio::Cancellable::NONE)
        .map_err(|e| format!("Could not move “{}” to Trash. {e}", path.display()))
}

/// Move to the requested name or an unused numbered sibling on the same
/// filesystem. Claim each candidate atomically, including the first one.
pub fn move_to_new_name(source: &Path, destination: &Path) -> io::Result<PathBuf> {
    let stem = destination
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let (base, start) = stem
        .rsplit_once(' ')
        .filter(|(base, n)| {
            !base.trim().is_empty()
                && !n.starts_with('0')
                && n.len() <= 3
                && n.bytes().all(|b| b.is_ascii_digit())
        })
        .and_then(|(base, n)| n.parse::<u32>().ok().map(|n| (base, n)))
        .unwrap_or((stem, 1));
    let mut candidate = destination.to_owned();
    for number in start + 1..=start + 10001 {
        match renameat_with(CWD, source, CWD, &candidate, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(candidate),
            Err(rustix::io::Errno::EXIST) => {
                let mut name = std::ffi::OsString::from(format!("{base} {number}"));
                if let Some(ext) = destination.extension() {
                    name.push(".");
                    name.push(ext);
                }
                candidate.set_file_name(name);
            }
            Err(err) => return Err(err.into()),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available numbered filename",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn skips_files_and_dangling_links_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("incoming");
        let original = dir.path().join("Notes.AppImage");
        let link = dir.path().join("Notes 2.AppImage");
        fs::write(&src, b"new").unwrap();
        fs::write(&original, b"old").unwrap();
        symlink("missing", &link).unwrap();
        let result = move_to_new_name(&src, &original).unwrap();
        assert_eq!(result, dir.path().join("Notes 3.AppImage"));
        assert_eq!(fs::read(result).unwrap(), b"new");
        assert_eq!(fs::read(original).unwrap(), b"old");
        assert!(link.is_symlink());
        assert!(!src.exists());
    }

    #[test]
    fn continues_small_counters_and_keeps_years_and_padding() {
        let dir = tempfile::tempdir().unwrap();
        for (name, next) in [
            ("Note 3.txt", "Note 4.txt"),
            ("Photo 2026.jpg", "Photo 2026 2.jpg"),
            ("List 02", "List 02 2"),
        ] {
            let src = dir.path().join("incoming");
            let dest = dir.path().join(name);
            fs::write(&src, b"new").unwrap();
            fs::write(&dest, b"old").unwrap();
            assert_eq!(
                move_to_new_name(&src, &dest).unwrap(),
                dir.path().join(next)
            );
        }
    }

    #[test]
    fn missing_destination_directory_preserves_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("incoming");
        fs::write(&src, b"new").unwrap();
        assert!(move_to_new_name(&src, &dir.path().join("missing/test")).is_err());
        assert_eq!(fs::read(src).unwrap(), b"new");
    }
}
