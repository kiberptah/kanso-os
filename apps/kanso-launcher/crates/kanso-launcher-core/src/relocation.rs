//! Track the directory entry the user picked. A name-only file monitor cannot
//! report the destination of a move to an unwatched directory. Linux O_PATH
//! handles follow renames, including moves of an enclosing directory, without
//! reading the executable or requiring permission to read its contents.
use crate::config::LauncherConfig;
use crate::entries::validate_executable;
use crate::paths::KansoLauncherPaths;
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

struct Target {
    saved: PathBuf,
    handle: File,
}

impl Target {
    fn open(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        // Track a selected symlink by its own name, preserving argv[0].
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(path)
            .ok()?;
        Some(Self {
            saved: path.to_owned(),
            handle,
        })
    }

    fn current(&self) -> Option<PathBuf> {
        let held = self.handle.metadata().ok()?;
        let same_entry = |path: &Path| {
            fs::symlink_metadata(path).is_ok_and(|m| m.dev() == held.dev() && m.ino() == held.ino())
        };
        // Keep the selected spelling, even through a symlinked parent.
        if same_entry(&self.saved) {
            return Some(self.saved.clone());
        }
        let path = fs::read_link(format!("/proc/self/fd/{}", self.handle.as_raw_fd())).ok()?;
        // Never interpret a "(deleted)" diagnostic, a reused pathname, or a
        // racing second rename as a new target.
        same_entry(&path).then_some(path)
    }
}

fn in_trash(paths: &KansoLauncherPaths, path: &Path) -> bool {
    path.starts_with(paths.data_home().join("Trash/files"))
        || path.ancestors().any(|p| {
            p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                s == ".Trash"
                    || s.strip_prefix(".Trash-")
                        .is_some_and(|id| id.parse::<u32>().is_ok())
            })
        })
}

#[derive(Default)]
pub struct ShortcutTracker {
    targets: BTreeMap<String, Target>,
    watches: BTreeSet<PathBuf>,
}

impl ShortcutTracker {
    /// Thunar's copy-and-remove fallback changes the inode. Accept a handoff
    /// only for the exact source we were following, after the source is gone.
    /// Normal reconciliation still checks the destination and current config.
    pub fn transferred(&mut self, from: &Path, to: &Path, device: u32, inode: u64) -> bool {
        let Some(target) = self.targets.values_mut().find(|t| t.saved == from) else {
            return false;
        };
        let Ok(old) = target.handle.metadata() else {
            return false;
        };
        if old.dev() != u64::from(device)
            || old.ino() != inode
            || !old.is_file()
            || !matches!(from.try_exists(), Ok(false))
        {
            return false;
        }
        let Some(next) = Target::open(to) else {
            return false;
        };
        if !next
            .handle
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == old.len())
        {
            return false;
        }
        target.handle = next.handle;
        true
    }

    /// Reconcile by ID and last saved path. A removed or explicitly retargeted
    /// shortcut must never be resurrected by an old monitor event.
    pub fn refresh(&mut self, paths: &KansoLauncherPaths, cfg: &mut LauncherConfig) -> bool {
        self.targets.retain(|id, target| {
            cfg.shortcuts
                .get(id)
                .is_some_and(|s| s.path == target.saved)
                && target.handle.metadata().is_ok_and(|m| m.nlink() > 0)
        });
        self.watches.clear();
        let mut changed = false;
        let mut occupied: BTreeSet<_> = cfg.shortcuts.values().map(|s| s.path.clone()).collect();
        for (id, shortcut) in &mut cfg.shortcuts {
            if !shortcut.path.is_absolute() {
                continue;
            }
            if let Entry::Vacant(entry) = self.targets.entry(id.clone()) {
                if let Some(target) = Target::open(&shortcut.path) {
                    entry.insert(target);
                }
            }
            let target = self.targets.get_mut(id);
            let current = target.as_deref().and_then(Target::current);
            // Keep following temporarily ineligible files (permission changes,
            // Trash) without adopting their paths. Watch the old name on unlink.
            let path = current.as_deref().unwrap_or(&shortcut.path);
            for ancestor in path.ancestors().take_while(|p| p.parent().is_some()) {
                if !self.watches.insert(ancestor.to_owned()) {
                    break; // The rest of this prefix is already covered.
                }
            }
            let (Some(target), Some(path)) = (target, current) else {
                continue;
            };
            if path == shortcut.path
                || occupied.contains(&path)
                || in_trash(paths, &path)
                || validate_executable(&path).is_err()
            {
                continue;
            }
            occupied.remove(&shortcut.path);
            occupied.insert(path.clone());
            shortcut.path.clone_from(&path);
            target.saved = path;
            changed = true;
        }
        changed
    }

    pub fn watch_paths(&self) -> &BTreeSet<PathBuf> {
        &self.watches
    }

    pub fn at_saved_path(&self, id: &str) -> bool {
        self.targets
            .get(id)
            .is_none_or(|t| t.current().as_ref() == Some(&t.saved))
    }

    pub fn release_mount(&mut self, root: &Path) {
        self.targets
            .retain(|_, target| !target.saved.starts_with(root));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_launcher_config, save_launcher_config};
    use crate::entries::{Details, Source};
    use crate::model::LaunchAction;
    use crate::pinned::{pin_app, resolve_installed_pins, PinnedBoardMetrics};
    use crate::provider::LauncherIndex;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn executable(path: &Path) {
        fs::write(path, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn shortcut(path: &Path) -> LauncherConfig {
        serde_json::from_value(serde_json::json!({"shortcuts": {
            "executable:1": {"path": path, "added_epoch_secs": 15}
        }}))
        .unwrap()
    }

    #[test]
    fn renamed_shortcut_keeps_id_pins_details_and_exact_argv_even_if_old_path_is_reused() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let old = home.path().join("Old");
        executable(&old);
        let mut cfg = shortcut(&old);
        let mut tracker = ShortcutTracker::default();
        let id = "executable:1";
        let metrics = PinnedBoardMetrics::for_launcher(&cfg);
        assert!(pin_app(&mut cfg, id, metrics));
        cfg.xwayland_apps.insert(id.into());
        let index = LauncherIndex::from_apps(vec![], &cfg);
        let source = Source::existing(&index.items[0], &cfg).unwrap();
        let details = Details {
            name: "My app".into(),
            description: "Custom".into(),
            icon: "test".into(),
        };
        source.save(&paths, &cfg, &index, &details, false).unwrap();
        cfg = load_launcher_config(&paths);
        assert!(!tracker.refresh(&paths, &mut cfg));
        let dir = home.path().join("New folder");
        fs::create_dir(&dir).unwrap();
        let new = dir.join("Moved 日 $HOME %U '");
        fs::rename(&old, &new).unwrap();
        executable(&old);
        assert!(tracker.refresh(&paths, &mut cfg));
        assert_eq!(cfg.shortcuts[id].path, new);
        assert!(tracker.watch_paths().contains(&dir));
        assert!(source.save(&paths, &cfg, &index, &details, false).is_err());
        assert!(source.remove(&paths, &cfg).is_err());
        save_launcher_config(&paths, &cfg).unwrap();
        let cfg = load_launcher_config(&paths);
        let index = LauncherIndex::from_apps(vec![], &cfg);
        let item = &index.items[0];
        assert_eq!(item.title, "My app");
        assert_eq!(item.subtitle.as_deref(), Some("Custom"));
        assert_eq!(item.icon.as_deref(), Some("test"));
        assert_eq!(item.added_epoch_secs, 15);
        assert!(cfg.xwayland_apps.contains(id));
        assert_eq!(resolve_installed_pins(&cfg.pinned_items, &index).len(), 1);
        assert_eq!(index.search("Moved")[0].id, id);
        assert!(
            matches!(&item.action, LaunchAction::ExecCommand { argv, .. }
            if argv == &[new.to_str().unwrap()])
        );
    }

    #[test]
    fn never_adopts_trash_ineligible_or_deleted_paths_and_follows_restoration() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let old = home.path().join("original");
        executable(&old);
        let mut cfg = shortcut(&old);
        let mut tracker = ShortcutTracker::default();
        tracker.refresh(&paths, &mut cfg);
        let trash = paths.data_home().join("Trash/files");
        fs::create_dir_all(&trash).unwrap();
        let mut last = old.clone();
        for path in [
            trash.join("app"),
            home.path().join("invalid.DESKTOP"),
            home.path().join("bad\nname"),
        ] {
            fs::rename(&last, &path).unwrap();
            assert!(!tracker.refresh(&paths, &mut cfg));
            assert_eq!(cfg.shortcuts["executable:1"].path, old);
            assert!(!tracker.at_saved_path("executable:1"));
            last = path;
        }
        let restored = home.path().join("Restored");
        fs::set_permissions(&last, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(last, &restored).unwrap();
        assert!(!tracker.refresh(&paths, &mut cfg));
        assert!(tracker.watch_paths().contains(&restored));
        fs::set_permissions(&restored, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(tracker.refresh(&paths, &mut cfg));
        assert_eq!(cfg.shortcuts["executable:1"].path, restored);
        fs::remove_file(&restored).unwrap();
        executable(&home.path().join("Restored (deleted)"));
        assert!(!tracker.refresh(&paths, &mut cfg));
        assert!(tracker.targets.is_empty());
        cfg.shortcuts.clear();
        tracker.refresh(&paths, &mut cfg);
        assert!(tracker.watch_paths().is_empty());
    }

    #[test]
    fn copy_remove_handoff_requires_matching_source_and_completed_move() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let old = home.path().join("before");
        let new = home.path().join("after");
        let link = home.path().join("link");
        executable(&old);
        let info = fs::metadata(&old).unwrap();
        let (dev, ino) = (info.dev() as u32, info.ino());
        let mut tracker = ShortcutTracker::default();
        let mut cfg = shortcut(&old);
        tracker.refresh(&paths, &mut cfg);
        fs::copy(&old, &new).unwrap();
        symlink(&new, &link).unwrap();
        assert!(!tracker.transferred(&old, &new, dev, ino));
        fs::remove_file(&old).unwrap();
        assert!(!tracker.transferred(&old, &new, dev, ino + 1));
        assert!(!tracker.transferred(&old, &link, dev, ino));
        assert!(tracker.transferred(&old, &new, dev, ino));
        assert!(tracker.refresh(&paths, &mut cfg));
        assert_eq!(cfg.shortcuts["executable:1"].path, new);
        assert!(!tracker.transferred(&old, &new, dev, ino));
    }
}
