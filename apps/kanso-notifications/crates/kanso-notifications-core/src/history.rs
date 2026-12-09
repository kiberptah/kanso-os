//! Atomic, user-private (`0600`) cross-session persistence for Active Center notifications.
//!
//! Only undismissed, non-transient Active notifications are written to
//! `~/.local/state/kanso/notifications-history.json`. Session Archive items are strictly
//! in-memory and never written to disk.

use crate::markup::sanitize_notification_body;
use crate::model::{
    NotificationHints, NotificationImage, NotificationRecord, NotificationStore, Urgency,
};
use crate::paths::{KansoNotificationPaths, PREVIEW_FILE_SUFFIX};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

const HISTORY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PersistedImage {
    FilePath { path: String },
    IconName { name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedNotification {
    id: u32,
    app_name: String,
    display_app_name: String,
    app_icon: String,
    summary: String,
    body_raw: String,
    urgency: Urgency,
    desktop_entry: Option<String>,
    category: Option<String>,
    value: Option<i32>,
    image: Option<PersistedImage>,
    thumbnail_path: Option<String>,
    created_epoch_ms: u64,
    updated_epoch_ms: u64,
    unread: bool,
    group_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedHistoryFile {
    schema_version: u32,
    saved_epoch_ms: u64,
    notifications: Vec<PersistedNotification>,
}

fn to_persisted_image(rec: &NotificationRecord) -> Option<PersistedImage> {
    if let Some(ref thumb) = rec.thumbnail_path {
        if Path::new(thumb).is_file() {
            return Some(PersistedImage::FilePath {
                path: thumb.clone(),
            });
        }
    }
    match rec.hints.image.as_ref()? {
        NotificationImage::FilePath(p) if Path::new(p).is_file() => {
            Some(PersistedImage::FilePath { path: p.clone() })
        }
        NotificationImage::IconName(n) if !n.trim().is_empty() => {
            Some(PersistedImage::IconName { name: n.clone() })
        }
        NotificationImage::Raw(_)
        | NotificationImage::FilePath(_)
        | NotificationImage::IconName(_) => None,
    }
}

pub fn save_persisted_history(
    paths: &KansoNotificationPaths,
    store: &NotificationStore,
    now_epoch_ms: u64,
) -> io::Result<()> {
    let history_path = paths.history_file_path();

    if !store.config().persist_history {
        if history_path.exists() {
            let _ = fs::remove_file(&history_path);
        }
        return Ok(());
    }

    if let Some(parent) = history_path.parent() {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let notifications: Vec<PersistedNotification> = store
        .active_records_for_persistence()
        .into_iter()
        .map(|rec| PersistedNotification {
            id: rec.id,
            app_name: rec.app_name.clone(),
            display_app_name: rec.display_app_name.clone(),
            app_icon: rec.app_icon.clone(),
            summary: rec.summary.clone(),
            body_raw: rec.body_raw.clone(),
            urgency: rec.hints.urgency,
            desktop_entry: rec.hints.desktop_entry.clone(),
            category: rec.hints.category.clone(),
            value: rec.hints.value,
            image: to_persisted_image(rec),
            thumbnail_path: rec.thumbnail_path.clone(),
            created_epoch_ms: rec.created_epoch_ms,
            updated_epoch_ms: rec.updated_epoch_ms,
            unread: rec.unread,
            group_key: rec.group_key.clone(),
        })
        .collect();

    let payload = PersistedHistoryFile {
        schema_version: HISTORY_SCHEMA_VERSION,
        saved_epoch_ms: now_epoch_ms,
        notifications,
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let tmp_path = history_path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp_path);
    let mut tmp_file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp_path)?;
    if let Err(err) = tmp_file
        .write_all(json.as_bytes())
        .and_then(|()| tmp_file.write_all(b"\n"))
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(tmp_file);
    let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    if let Err(err) = fs::rename(&tmp_path, &history_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub fn load_persisted_history(paths: &KansoNotificationPaths) -> Vec<NotificationRecord> {
    let history_path = paths.history_file_path();
    let Ok(raw) = fs::read_to_string(&history_path) else {
        return Vec::new();
    };
    let Ok(file) = serde_json::from_str::<PersistedHistoryFile>(&raw) else {
        return Vec::new();
    };
    if file.schema_version == 0 {
        return Vec::new();
    }

    file.notifications
        .into_iter()
        .map(|p| {
            let (body_markup, body_plain) = sanitize_notification_body(&p.body_raw);
            let thumb = p.thumbnail_path.filter(|path| Path::new(path).is_file());
            let image = match p.image {
                Some(PersistedImage::FilePath { path }) if Path::new(&path).is_file() => {
                    Some(NotificationImage::FilePath(path))
                }
                Some(PersistedImage::IconName { name }) if !name.trim().is_empty() => {
                    Some(NotificationImage::IconName(name))
                }
                _ => thumb.clone().map(NotificationImage::FilePath),
            };
            NotificationRecord {
                id: p.id,
                app_name: p.app_name,
                display_app_name: p.display_app_name,
                app_icon: p.app_icon,
                summary: p.summary,
                body_raw: p.body_raw,
                body_markup,
                body_plain,
                actions: Vec::new(),
                has_default_action: false,
                inline_reply_label: None,
                hints: NotificationHints {
                    urgency: p.urgency,
                    desktop_entry: p.desktop_entry,
                    category: p.category,
                    transient: false,
                    resident: false,
                    action_icons: false,
                    value: p.value,
                    synchronous: None,
                    image,
                    inline_reply_placeholder: None,
                },
                effective_timeout_ms: 0,
                created_epoch_ms: p.created_epoch_ms,
                updated_epoch_ms: p.updated_epoch_ms,
                archived_epoch_ms: None,
                toast_visible: false,
                in_center: true,
                unread: p.unread,
                restored_from_disk: true,
                thumbnail_path: thumb,
                group_key: p.group_key,
            }
        })
        .collect()
}

/// Removes the cached 44px thumbnail and bounded preview image for each id.
pub fn remove_thumbnails_for_ids(paths: &KansoNotificationPaths, ids: &[u32]) {
    for &id in ids {
        for p in [paths.thumb_path(id), paths.preview_path(id)] {
            if p.exists() {
                let _ = fs::remove_file(p);
            }
        }
    }
}

/// Parses the notification id from a cache file stem (`<id>` or `<id>-preview`).
fn cache_stem_id(stem: &str) -> Option<u32> {
    stem.strip_suffix(PREVIEW_FILE_SUFFIX)
        .unwrap_or(stem)
        .parse::<u32>()
        .ok()
}

pub fn prune_orphaned_thumbnails(paths: &KansoNotificationPaths, live_ids: &HashSet<u32>) {
    let dir = paths.thumbs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("png") {
            continue;
        }
        let keep = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(cache_stem_id)
            .is_some_and(|id| live_ids.contains(&id));
        if !keep {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NotificationsConfig;
    use crate::model::{CloseReason, IncomingNotification, NotificationAction};
    use tempfile::TempDir;

    #[test]
    fn persists_only_active_non_transient_and_hydrates_cleanly_after_relogin() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        let mut store = NotificationStore::new(NotificationsConfig::default());

        let t0 = 1_700_000_000_000u64;
        let active = store.notify(
            IncomingNotification {
                app_name: "Telegram".into(),
                resolved_app_name: Some("Telegram".into()),
                resolved_app_icon: Some("telegram".into()),
                replaces_id: 0,
                app_icon: "telegram".into(),
                summary: "Alex".into(),
                body: "See <b>you</b> at <a href=\"https://kanso.os\">Kanso</a>".into(),
                actions: vec![NotificationAction {
                    key: "default".into(),
                    label: "Open".into(),
                }],
                hints: NotificationHints {
                    desktop_entry: Some("org.telegram.desktop".into()),
                    ..NotificationHints::default()
                },
                expire_timeout_ms: -1,
            },
            t0,
        );

        let archived = store.notify(
            IncomingNotification {
                app_name: "Build".into(),
                resolved_app_name: None,
                resolved_app_icon: None,
                replaces_id: 0,
                app_icon: String::new(),
                summary: "Done".into(),
                body: "Archived item must not survive relogin".into(),
                actions: vec![],
                hints: NotificationHints::default(),
                expire_timeout_ms: -1,
            },
            t0 + 1_000,
        );
        store.archive_notification(archived.id, CloseReason::Dismissed, t0 + 2_000, true);

        save_persisted_history(&paths, &store, t0 + 3_000).unwrap();

        // Simulate fresh login 1 hour later
        let loaded = load_persisted_history(&paths);
        assert_eq!(loaded.len(), 1);
        let mut store2 = NotificationStore::new(NotificationsConfig::default());
        let pruned = store2.hydrate_persisted(loaded, t0 + 3_600_000);
        assert!(pruned.is_empty());
        assert_eq!(store2.state_snapshot().total_count, 1);
        assert_eq!(store2.state_snapshot().unread_count, 1);
        assert_eq!(store2.state_snapshot().archive_count, 0);

        let rec = store2.get(active.id).unwrap();
        assert!(rec.restored_from_disk);
        assert!(!rec.toast_visible);
        assert!(rec.actions.is_empty());
        assert!(rec.body_markup.contains("<b>you</b>"));

        // New notification IDs must not collide with restored IDs
        let next = store2.notify(
            IncomingNotification {
                app_name: "New".into(),
                resolved_app_name: None,
                resolved_app_icon: None,
                replaces_id: 0,
                app_icon: String::new(),
                summary: "Next".into(),
                body: String::new(),
                actions: vec![],
                hints: NotificationHints::default(),
                expire_timeout_ms: -1,
            },
            t0 + 3_700_000,
        );
        assert!(next.id > active.id);
    }

    #[test]
    fn hydrates_drop_items_older_than_72h_ttl_and_prunes_orphaned_thumbs() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        fs::create_dir_all(paths.thumbs_dir()).unwrap();
        fs::write(paths.thumb_path(1), b"fake-png").unwrap();
        fs::write(paths.thumb_path(999), b"orphan-png").unwrap();

        let mut store = NotificationStore::new(NotificationsConfig::default());
        let t0 = 1_700_000_000_000u64;
        store.notify(
            IncomingNotification {
                app_name: "App".into(),
                resolved_app_name: None,
                resolved_app_icon: None,
                replaces_id: 0,
                app_icon: String::new(),
                summary: "Stale".into(),
                body: String::new(),
                actions: vec![],
                hints: NotificationHints::default(),
                expire_timeout_ms: -1,
            },
            t0,
        );
        save_persisted_history(&paths, &store, t0).unwrap();

        let loaded = load_persisted_history(&paths);
        let mut store2 = NotificationStore::new(NotificationsConfig::default());
        let pruned = store2.hydrate_persisted(loaded, t0 + 73 * 3_600_000);
        assert_eq!(pruned, vec![1]);
        assert_eq!(store2.state_snapshot().total_count, 0);

        prune_orphaned_thumbnails(&paths, &store2.all_live_ids());
        assert!(!paths.thumb_path(1).exists());
        assert!(!paths.thumb_path(999).exists());
    }

    #[test]
    fn preview_images_follow_thumbnail_cleanup() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        fs::create_dir_all(paths.thumbs_dir()).unwrap();
        for id in [1u32, 2, 3] {
            fs::write(paths.thumb_path(id), b"thumb").unwrap();
            fs::write(paths.preview_path(id), b"preview").unwrap();
        }

        remove_thumbnails_for_ids(&paths, &[1]);
        assert!(!paths.thumb_path(1).exists());
        assert!(!paths.preview_path(1).exists());

        let live: HashSet<u32> = [2u32].into_iter().collect();
        prune_orphaned_thumbnails(&paths, &live);
        assert!(paths.thumb_path(2).exists());
        assert!(paths.preview_path(2).exists());
        assert!(!paths.thumb_path(3).exists());
        assert!(!paths.preview_path(3).exists());

        assert_eq!(cache_stem_id("42"), Some(42));
        assert_eq!(cache_stem_id("42-preview"), Some(42));
        assert_eq!(cache_stem_id("42-other"), None);
        assert_eq!(cache_stem_id("-preview"), None);
    }

    #[test]
    fn saves_history_file_with_0600_permissions() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        let mut store = NotificationStore::new(NotificationsConfig::default());
        store.notify(
            IncomingNotification {
                app_name: "App".into(),
                resolved_app_name: None,
                resolved_app_icon: None,
                replaces_id: 0,
                app_icon: String::new(),
                summary: "Secret".into(),
                body: "Sensitive body".into(),
                actions: vec![],
                hints: NotificationHints::default(),
                expire_timeout_ms: -1,
            },
            1_000,
        );
        save_persisted_history(&paths, &store, 1_000).unwrap();
        let meta = fs::metadata(paths.history_file_path()).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
}
