//! A short-lived undo token for one capture. GIO chooses the Trash directory
//! and may rename duplicate basenames, so follow the open file across its move.
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub struct Trashed {
    original: PathBuf,
    stored: PathBuf,
    file: File,
    info: PathBuf,
    metadata: File,
}

fn open(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    Ok(file)
}

fn matches_file(path: &Path, file: &File) -> bool {
    let Ok(current) = path.symlink_metadata() else {
        return false;
    };
    file.metadata()
        .is_ok_and(|m| (m.dev(), m.ino()) == (current.dev(), current.ino()))
}

pub fn trash(path: PathBuf) -> Result<Trashed> {
    let file = open(&path)?;
    kanso_files::move_to_trash(&path).map_err(anyhow::Error::msg)?;
    locate(path, file).context("Moved to Trash. Restore from Trash in Files.")
}

fn locate(original: PathBuf, file: File) -> Result<Trashed> {
    let stored = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    let files = stored.parent().context("Missing Trash folder")?;
    ensure!(
        files.ends_with("files") && matches_file(&stored, &file),
        "Trash entry unavailable"
    );
    let mut name = stored.file_name().unwrap().to_owned();
    name.push(".trashinfo");
    let info = files
        .parent()
        .context("Missing Trash directory")?
        .join("info")
        .join(name);
    let metadata = open(&info)?;
    Ok(Trashed {
        original,
        stored,
        file,
        info,
        metadata,
    })
}

pub enum Restore {
    Done(PathBuf),
    Conflict(Trashed, PathBuf),
}

impl Trashed {
    pub fn restore(self, approved: Option<PathBuf>) -> Result<Restore> {
        ensure!(
            matches_file(&self.stored, &self.file) && matches_file(&self.info, &self.metadata),
            "This capture is no longer in Trash"
        );
        let target = approved.as_ref().unwrap_or(&self.original);
        if approved.is_none() && self.original.symlink_metadata().is_ok() {
            let stem = target
                .file_stem()
                .context("Missing name")?
                .to_string_lossy();
            let ext = target
                .extension()
                .context("Missing extension")?
                .to_string_lossy();
            for n in 2..=10001 {
                let next = target.with_file_name(format!("{stem} {n}.{ext}"));
                if next
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    return Ok(Restore::Conflict(self, next));
                }
            }
            anyhow::bail!("No free filename. The capture remains in Trash.");
        }
        let restored = kanso_files::move_to_new_name(&self.stored, target)
            .context("Could not restore the capture. It remains in Trash.")?;
        // Only the generated index entry for this exact moved file is ours.
        if matches_file(&self.info, &self.metadata) {
            if let Err(error) = fs::remove_file(&self.info) {
                eprintln!("Could not clean up restored Trash metadata. {error}");
            }
        }
        Ok(Restore::Done(restored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires scripts/run-isolated-session.py"]
    fn undo_uses_exact_entry_and_never_replaces() -> Result<()> {
        assert!(std::env::var_os("KANSO_ISOLATED_SESSION").is_some());
        let dir = tempfile::tempdir_in(crate::home())?;
        let path = dir.path().join("Video #1.mp4");
        fs::write(&path, "older")?;
        let older = trash(path.clone())?;
        fs::write(&path, "newer")?;
        let newer = trash(path.clone())?;
        let info = newer.info.clone();
        assert!(matches!(newer.restore(None)?, Restore::Done(_)));
        assert_eq!(fs::read_to_string(&path)?, "newer");
        assert!(!info.exists());
        let Restore::Conflict(older, candidate) = older.restore(None)? else {
            panic!()
        };
        assert_eq!(fs::read_to_string(&older.stored)?, "older");
        fs::write(&candidate, "occupied")?;
        let Restore::Done(restored) = older.restore(Some(candidate.clone()))? else {
            panic!()
        };
        assert_eq!(fs::read_to_string(&restored)?, "older");
        assert_eq!(fs::read_to_string(&candidate)?, "occupied");
        assert_eq!(fs::read_to_string(&path)?, "newer");
        let stale = trash(restored)?;
        fs::rename(&stale.stored, dir.path().join("elsewhere"))?;
        fs::write(&stale.stored, "unrelated")?;
        let unrelated = stale.stored.clone();
        assert!(stale.restore(None).is_err());
        assert_eq!(fs::read_to_string(unrelated)?, "unrelated");
        Ok(())
    }
}
