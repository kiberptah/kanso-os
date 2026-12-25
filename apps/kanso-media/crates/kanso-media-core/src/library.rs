//! Recording time is independent of when the finished file appeared in Captures.
use chrono::{DateTime, Local};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn relative(at: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(at).unwrap_or_default().as_secs();
    match secs {
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} hr ago", secs / 3600),
        86400..172800 => "1 day ago".into(),
        _ => format!("{} days ago", secs / 86400),
    }
}

pub fn exact(at: SystemTime) -> String {
    DateTime::<Local>::from(at)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

// Keep a bounded record of the displayed files without storing filenames.
// Birth time distinguishes a new file that reused a deleted video's inode.
type Identity = (u64, u64, Option<SystemTime>);
fn identity(meta: &fs::Metadata) -> Identity {
    (meta.dev(), meta.ino(), meta.created().ok())
}

#[derive(Default)]
pub struct Visit {
    previous: Option<(SystemTime, Vec<Identity>)>,
}

impl Visit {
    fn path(screenshots: bool) -> PathBuf {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::home().join(".local/state"))
            .join(if screenshots {
                "kanso/media-screenshots-visit.json"
            } else {
                "kanso/media-captures-visit.json"
            })
    }

    pub fn open(screenshots: bool) -> Self {
        Self::read(&Self::path(screenshots))
    }

    fn read(path: &Path) -> Self {
        Self {
            previous: fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok()),
        }
    }

    pub fn remember(screenshots: bool, items: &[PathBuf]) {
        if let Err(error) = Self::write(&Self::path(screenshots), items) {
            eprintln!("Could not remember gallery visit. {error}");
        }
    }

    fn write(path: &Path, items: &[PathBuf]) -> anyhow::Result<()> {
        let ids: Vec<_> = items
            .iter()
            .filter_map(|p| p.metadata().ok().map(|m| identity(&m)))
            .collect();
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(file.as_file(), &(SystemTime::now(), ids))?;
        file.persist(path)?;
        Ok(())
    }

    pub fn is_new(&self, meta: &fs::Metadata) -> bool {
        // Publication changes ctime even for an old clip. Older rows exposed
        // by removing a video from the twelve-item grid are not new arrivals.
        let published = UNIX_EPOCH
            + std::time::Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec() as u32);
        self.previous
            .as_ref()
            .is_some_and(|(last, seen)| published > *last && !seen.contains(&identity(meta)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn independent_gallery_history() {
        assert_ne!(Visit::path(true), Visit::path(false));
    }
    #[test]
    fn age_boundaries() {
        for (secs, label) in [
            (0, "Just now"),
            (60, "1 min ago"),
            (3600, "1 hr ago"),
            (86400, "1 day ago"),
            (172800, "2 days ago"),
        ] {
            assert_eq!(
                relative(UNIX_EPOCH, UNIX_EPOCH + Duration::from_secs(secs)),
                label
            );
        }
    }
    #[test]
    fn old_recording_published_after_visit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("visit");
        let video = dir.path().join("video.mp4");
        let file = fs::File::create(&video).unwrap();
        file.set_modified(UNIX_EPOCH).unwrap();
        let meta = file.metadata().unwrap();
        assert!(!Visit::read(&path).is_new(&meta));
        let visit = Visit {
            previous: Some((UNIX_EPOCH, vec![])),
        };
        assert!(visit.is_new(&meta));
        Visit::write(&path, &[video]).unwrap();
        assert!(visit.is_new(&meta));
        assert!(!Visit::read(&path).is_new(&meta));
    }
}
