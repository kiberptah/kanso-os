use crate::config::NotificationsConfig;
use crate::markup::sanitize_notification_body;
use crate::wayfire::Focus;
use kanso_wayfire_ipc::{State, Update};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const INLINE_REPLY_ACTION_KEY: &str = "inline-reply";
pub const DEFAULT_ACTION_KEY: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    Low = 0,
    #[default]
    Normal = 1,
    Critical = 2,
}

impl Urgency {
    pub fn from_u8(val: u8) -> Self {
        match val {
            0 => Self::Low,
            2 => Self::Critical,
            _ => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    ClosedByCall = 3,
    Undefined = 4,
}

impl CloseReason {
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub key: String,
    pub label: String,
}

pub const MAX_RAW_IMAGE_DIMENSION: i32 = 4096;
pub const MAX_RAW_IMAGE_ROWSTRIDE_PADDING: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawImageData {
    pub width: i32,
    pub height: i32,
    pub rowstride: i32,
    pub has_alpha: bool,
    pub bits_per_sample: i32,
    pub channels: i32,
    pub data: Vec<u8>,
}

/// Validates freedesktop `image-data` metadata and buffer length, returning the
/// required minimum byte slice length (`(height - 1) * rowstride + width * channels`).
pub fn validate_raw_image_metadata(
    width: i32,
    height: i32,
    rowstride: i32,
    has_alpha: bool,
    bits_per_sample: i32,
    channels: i32,
    data_len: usize,
) -> Option<usize> {
    if !(1..=MAX_RAW_IMAGE_DIMENSION).contains(&width)
        || !(1..=MAX_RAW_IMAGE_DIMENSION).contains(&height)
        || bits_per_sample != 8
        || !(channels == 3 || channels == 4)
        || has_alpha != (channels == 4)
    {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let c = channels as usize;
    let min_rowstride = w.checked_mul(c)?;
    let rowstride_u = usize::try_from(rowstride).ok()?;
    if rowstride_u < min_rowstride || rowstride_u > min_rowstride + MAX_RAW_IMAGE_ROWSTRIDE_PADDING
    {
        return None;
    }
    let min_len = (h - 1)
        .checked_mul(rowstride_u)?
        .checked_add(min_rowstride)?;
    if data_len < min_len {
        return None;
    }
    Some(min_len)
}

impl RawImageData {
    pub fn is_valid(&self) -> bool {
        validate_raw_image_metadata(
            self.width,
            self.height,
            self.rowstride,
            self.has_alpha,
            self.bits_per_sample,
            self.channels,
            self.data.len(),
        )
        .is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationImage {
    Raw(RawImageData),
    FilePath(String),
    IconName(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationHints {
    pub urgency: Urgency,
    pub desktop_entry: Option<String>,
    pub category: Option<String>,
    pub transient: bool,
    pub resident: bool,
    pub action_icons: bool,
    pub value: Option<i32>,
    pub synchronous: Option<String>,
    pub image: Option<NotificationImage>,
    pub inline_reply_placeholder: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IncomingNotification {
    pub app_name: String,
    pub resolved_app_name: Option<String>,
    pub resolved_app_icon: Option<String>,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<NotificationAction>,
    pub hints: NotificationHints,
    pub expire_timeout_ms: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationSummaryDto {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    pub unread: bool,
    pub toast_visible: bool,
    pub in_center: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub restored: bool,
    pub created_epoch_ms: u64,
    pub has_inline_reply: bool,
    pub progress: Option<i32>,
    pub action_count: usize,
}

#[derive(Debug, Clone)]
pub struct NotificationRecord {
    pub id: u32,
    pub app_name: String,
    pub display_app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body_raw: String,
    pub body_markup: String,
    pub body_plain: String,
    pub actions: Vec<NotificationAction>,
    pub has_default_action: bool,
    pub inline_reply_label: Option<String>,
    pub hints: NotificationHints,
    pub effective_timeout_ms: u32,
    pub created_epoch_ms: u64,
    pub updated_epoch_ms: u64,
    pub archived_epoch_ms: Option<u64>,
    pub toast_visible: bool,
    pub in_center: bool,
    pub unread: bool,
    /// True when hydrated from disk across relogin OR restored after D-Bus close
    /// (live D-Bus actions/inline-reply are no longer bound to a live sender).
    pub restored_from_disk: bool,
    /// Optional cached 44x44 PNG thumbnail path on disk for raw `image-data` avatars.
    pub thumbnail_path: Option<String>,
    pub group_key: String,
}

impl NotificationRecord {
    pub fn to_summary_dto(&self, archived: bool) -> NotificationSummaryDto {
        NotificationSummaryDto {
            id: self.id,
            app_name: self.display_app_name.clone(),
            summary: self.summary.clone(),
            body: self.body_plain.clone(),
            urgency: self.hints.urgency,
            unread: self.unread && !archived,
            toast_visible: self.toast_visible && !archived,
            in_center: self.in_center && !archived,
            archived,
            restored: self.restored_from_disk,
            created_epoch_ms: self.created_epoch_ms,
            has_inline_reply: !archived
                && !self.restored_from_disk
                && self.inline_reply_label.is_some(),
            progress: self.hints.value,
            action_count: if archived || self.restored_from_disk {
                0
            } else {
                self.actions.len()
            },
        }
    }

    pub fn visible_actions(&self) -> Vec<&NotificationAction> {
        if self.restored_from_disk || self.archived_epoch_ms.is_some() {
            return Vec::new();
        }
        self.actions
            .iter()
            .filter(|a| a.key != DEFAULT_ACTION_KEY && a.key != INLINE_REPLY_ACTION_KEY)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CenterGroup {
    pub group_key: String,
    pub display_app_name: String,
    pub app_icon: String,
    pub ids: Vec<u32>,
    pub expanded: bool,
    pub latest_epoch_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InhibitorInfo {
    pub id: String,
    pub reason: String,
    pub ref_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub visible: bool,
    pub unread_count: usize,
    pub total_count: usize,
    #[serde(default)]
    pub archive_count: usize,
    pub dnd: bool,
    pub inhibited: bool,
    pub effective_dnd: bool,
    pub fullscreen_active: bool,
    #[serde(default)]
    pub wayfire_state: String,
    #[serde(default)]
    pub focused_output: Option<String>,
    pub inhibit_reasons: Vec<String>,
    pub visible_toast_count: usize,
    pub overflow_toast_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyOutcome {
    pub id: u32,
    pub replaced_existing: bool,
    pub show_toast: bool,
    pub timeout_ms: u32,
    pub closed_ids: Vec<(u32, CloseReason)>,
    pub evicted_ids: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovalOutcome {
    pub closed_dbus: Vec<(u32, CloseReason)>,
    pub permanently_removed: Vec<u32>,
    pub archived_count: usize,
}

#[derive(Debug, Clone)]
pub struct NotificationStore {
    next_id: u32,
    records: HashMap<u32, NotificationRecord>,
    /// Active Center/toast records ordered newest-first.
    order_newest_first: Vec<u32>,
    /// Currently visible floating toast IDs ordered newest-first.
    toast_queue: Vec<u32>,
    fullscreen_pending: Vec<u32>,
    /// Session-scoped Archive (strictly in-memory; never persisted to disk).
    archive_records: HashMap<u32, NotificationRecord>,
    archive_order_newest_first: Vec<u32>,
    /// Stack of recent user archive batches (`[id]` or Clear Group / Clear All IDs) for Ctrl+Z undo.
    undo_stack: Vec<Vec<u32>>,
    expanded_groups: HashSet<String>,
    center_visible: bool,
    dnd: bool,
    wayfire_state: State,
    focus: Focus,
    inhibitors: BTreeMap<String, InhibitorInfo>,
    config: NotificationsConfig,
}

fn fallback_kanso_app_icon(app_name: &str) -> Option<&'static str> {
    match app_name.trim().to_ascii_lowercase().as_str() {
        "kanso screenshot" => Some("accessories-screenshot"),
        "kanso settings" => Some("preferences-desktop-tweaks"),
        "kanso volume" => Some("audio-volume-high-symbolic"),
        _ => None,
    }
}

impl NotificationStore {
    pub fn new(config: NotificationsConfig) -> Self {
        Self {
            next_id: 1,
            records: HashMap::new(),
            order_newest_first: Vec::new(),
            toast_queue: Vec::new(),
            fullscreen_pending: Vec::new(),
            archive_records: HashMap::new(),
            archive_order_newest_first: Vec::new(),
            undo_stack: Vec::new(),
            expanded_groups: HashSet::new(),
            center_visible: false,
            dnd: false,
            wayfire_state: State::Connecting,
            focus: Focus::default(),
            inhibitors: BTreeMap::new(),
            config: config.sanitized(),
        }
    }

    pub fn config(&self) -> &NotificationsConfig {
        &self.config
    }

    pub fn update_config(
        &mut self,
        config: NotificationsConfig,
        now_epoch_ms: u64,
    ) -> RemovalOutcome {
        self.config = config.sanitized();
        let mut out = self.prune_expired(now_epoch_ms);
        let lim = self.enforce_history_limits(now_epoch_ms);
        out.closed_dbus.extend(lim.closed_dbus);
        out.permanently_removed.extend(lim.permanently_removed);
        out.permanently_removed.extend(self.enforce_archive_limit());
        out
    }

    /// Hydrates persisted Active Center notifications from disk on daemon startup.
    /// Applies TTL expiration and per-app / global caps, ensures `next_id` never collides,
    /// never shows floating toasts, and strips stale D-Bus actions/inline-reply.
    /// Returns IDs of pruned/expired records (for thumbnail cleanup).
    pub fn hydrate_persisted(
        &mut self,
        persisted: Vec<NotificationRecord>,
        now_epoch_ms: u64,
    ) -> Vec<u32> {
        let mut pruned_ids = Vec::new();
        let retention_ms = self.config.retention_ms();
        let mut max_seen_id = 0u32;

        // Sort newest-first so cap checks keep the most recent entries per app.
        let mut sorted = persisted;
        sorted.sort_by_key(|a| std::cmp::Reverse(a.updated_epoch_ms));

        let mut per_app_counts: HashMap<String, usize> = HashMap::new();

        for mut rec in sorted {
            if rec.id == 0 {
                continue;
            }
            max_seen_id = max_seen_id.max(rec.id);

            // Enforce TTL on startup
            if let Some(ttl) = retention_ms {
                if now_epoch_ms.saturating_sub(rec.created_epoch_ms) >= ttl {
                    pruned_ids.push(rec.id);
                    continue;
                }
            }

            // Enforce per-app & global active caps
            let app_count = per_app_counts.entry(rec.group_key.clone()).or_insert(0);
            if *app_count >= self.config.max_per_app_history
                || self.order_newest_first.len() >= self.config.max_total_history
            {
                pruned_ids.push(rec.id);
                continue;
            }
            *app_count += 1;

            if rec.app_icon.trim().is_empty() {
                if let Some(NotificationImage::IconName(ref name)) = rec.hints.image {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        rec.app_icon = trimmed.to_string();
                    }
                }
            }
            if rec.app_icon.trim().is_empty() {
                if let Some(builtin) = fallback_kanso_app_icon(&rec.display_app_name)
                    .or_else(|| fallback_kanso_app_icon(&rec.app_name))
                {
                    rec.app_icon = builtin.to_string();
                }
            }

            rec.toast_visible = false;
            rec.in_center = true;
            rec.restored_from_disk = true;
            rec.archived_epoch_ms = None;
            rec.actions.clear();
            rec.has_default_action = false;
            rec.inline_reply_label = None;
            rec.hints.transient = false;

            let id = rec.id;
            self.records.insert(id, rec);
            self.order_newest_first.push(id);
        }

        if max_seen_id >= self.next_id {
            self.next_id = max_seen_id.saturating_add(1).max(1);
        }

        pruned_ids
    }

    pub fn is_center_visible(&self) -> bool {
        self.center_visible
    }

    pub fn set_center_visible(&mut self, visible: bool, now_epoch_ms: u64) -> RemovalOutcome {
        self.center_visible = visible;
        let mut out = RemovalOutcome::default();
        if visible {
            self.fullscreen_pending.clear();
            // Opening Notification Center hides floating toasts and marks Active items read.
            let drained = std::mem::take(&mut self.toast_queue);
            for id in drained {
                let is_transient = self.records.get(&id).is_some_and(|r| r.hints.transient);
                if is_transient {
                    let arch =
                        self.archive_notification(id, CloseReason::Expired, now_epoch_ms, false);
                    out.closed_dbus.extend(arch.closed_dbus);
                    out.permanently_removed.extend(arch.permanently_removed);
                } else if let Some(rec) = self.records.get_mut(&id) {
                    rec.toast_visible = false;
                }
            }
            for rec in self.records.values_mut() {
                if rec.in_center {
                    rec.unread = false;
                }
            }
            let exp = self.prune_expired(now_epoch_ms);
            out.closed_dbus.extend(exp.closed_dbus);
            out.permanently_removed.extend(exp.permanently_removed);
            self.prune_orphans();
        }
        out
    }

    pub fn is_dnd(&self) -> bool {
        self.dnd
    }

    pub fn set_dnd(&mut self, enabled: bool) {
        self.dnd = enabled;
        if enabled {
            self.fullscreen_pending.clear();
        }
    }

    pub fn toggle_dnd(&mut self) -> bool {
        self.set_dnd(!self.dnd);
        self.dnd
    }

    pub fn focused_output(&self) -> Option<&str> {
        self.focus.output.as_deref()
    }

    /// Keep the last known fullscreen inhibitor during recovery. Replace the
    /// entire view set before advertising a restored connection.
    pub fn apply_wayfire_update(&mut self, update: Update<Focus>) -> bool {
        let previous = self.focus.fullscreen_active();
        match update {
            Update::State(state) => self.wayfire_state = state,
            Update::Ready(focus) => {
                self.focus = focus;
                self.wayfire_state = State::Ready;
            }
            Update::Event(event) => self.focus.apply_event(&event),
        }
        self.focus.fullscreen_active() != previous
    }

    pub fn inhibit(&mut self, id: &str, reason: &str) {
        let key = id.trim();
        if key.is_empty() {
            return;
        }
        if key != "screen-share" || self.config.auto_dnd_screen_share {
            self.fullscreen_pending.clear();
        }
        let reason_str = if reason.trim().is_empty() {
            key.to_string()
        } else {
            reason.trim().to_string()
        };
        let entry = self
            .inhibitors
            .entry(key.to_string())
            .or_insert(InhibitorInfo {
                id: key.to_string(),
                reason: reason_str.clone(),
                ref_count: 0,
            });
        entry.ref_count = entry.ref_count.saturating_add(1);
        entry.reason = reason_str;
    }

    pub fn uninhibit(&mut self, id: &str, all: bool) -> bool {
        let key = id.trim();
        if key.is_empty() {
            return false;
        }
        if all {
            return self.inhibitors.remove(key).is_some();
        }
        let Some(entry) = self.inhibitors.get_mut(key) else {
            return false;
        };
        if entry.ref_count <= 1 {
            self.inhibitors.remove(key);
        } else {
            entry.ref_count -= 1;
        }
        true
    }

    pub fn clear_inhibitors(&mut self) -> bool {
        if self.inhibitors.is_empty() {
            return false;
        }
        self.inhibitors.clear();
        true
    }

    fn external_inhibit_reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        for info in self.inhibitors.values() {
            if info.id == "screen-share" && !self.config.auto_dnd_screen_share {
                continue;
            }
            if info.ref_count > 0 {
                reasons.push(info.reason.clone());
            }
        }
        reasons
    }

    pub fn active_inhibit_reasons(&self) -> Vec<String> {
        let mut reasons = self.external_inhibit_reasons();
        if self.focus.fullscreen_active() && self.config.auto_dnd_fullscreen {
            reasons.push("Fullscreen app".to_string());
        }
        reasons
    }

    pub fn is_inhibited(&self) -> bool {
        !self.active_inhibit_reasons().is_empty()
    }

    pub fn is_effective_dnd(&self) -> bool {
        self.dnd || self.is_inhibited()
    }

    pub fn get(&self, id: u32) -> Option<&NotificationRecord> {
        self.records.get(&id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut NotificationRecord> {
        self.records.get_mut(&id)
    }

    pub fn get_archived(&self, id: u32) -> Option<&NotificationRecord> {
        self.archive_records.get(&id)
    }

    pub fn set_thumbnail_path(&mut self, id: u32, path: String) {
        if let Some(rec) = self.records.get_mut(&id) {
            if matches!(rec.hints.image, Some(NotificationImage::Raw(_))) {
                rec.hints.image = Some(NotificationImage::FilePath(path.clone()));
            }
            rec.thumbnail_path = Some(path.clone());
        }
        if let Some(rec) = self.archive_records.get_mut(&id) {
            if matches!(rec.hints.image, Some(NotificationImage::Raw(_))) {
                rec.hints.image = Some(NotificationImage::FilePath(path.clone()));
            }
            rec.thumbnail_path = Some(path);
        }
    }

    pub fn peek_target_id(&self, incoming: &IncomingNotification) -> u32 {
        if incoming.replaces_id != 0 && self.records.contains_key(&incoming.replaces_id) {
            return incoming.replaces_id;
        }
        if let Some(ref sync_tag) = incoming.hints.synchronous {
            if !sync_tag.is_empty() {
                if let Some((&existing_id, _)) = self
                    .records
                    .iter()
                    .find(|(_, r)| r.hints.synchronous.as_deref() == Some(sync_tag.as_str()))
                {
                    return existing_id;
                }
            }
        }
        if incoming.replaces_id != 0 {
            return incoming.replaces_id;
        }
        self.next_id
    }

    pub fn all_live_ids(&self) -> HashSet<u32> {
        let mut set: HashSet<u32> = self.records.keys().copied().collect();
        set.extend(self.archive_records.keys().copied());
        set
    }

    pub fn unread_active_ids(&self) -> HashSet<u32> {
        self.records
            .values()
            .filter(|r| r.in_center && r.unread)
            .map(|r| r.id)
            .collect()
    }

    pub fn all_records_newest_first(&self) -> Vec<&NotificationRecord> {
        self.order_newest_first
            .iter()
            .filter_map(|id| self.records.get(id))
            .collect()
    }

    pub fn active_records_for_persistence(&self) -> Vec<&NotificationRecord> {
        self.order_newest_first
            .iter()
            .filter_map(|id| self.records.get(id))
            .filter(|r| r.in_center && !r.hints.transient)
            .collect()
    }

    pub fn archived_records_newest_first(&self) -> Vec<&NotificationRecord> {
        self.archive_order_newest_first
            .iter()
            .filter_map(|id| self.archive_records.get(id))
            .collect()
    }

    pub fn archive_len(&self) -> usize {
        self.archive_records.len()
    }

    pub fn can_undo(&self) -> bool {
        self.undo_stack
            .iter()
            .rev()
            .any(|batch| batch.iter().any(|id| self.archive_records.contains_key(id)))
    }

    /// Only replay recent, unread Center items once, with a fresh display timer.
    pub fn resume_fullscreen_toasts(&mut self, now_ms: u64) -> Vec<(u32, u32)> {
        if self.focus.fullscreen_active() {
            return Vec::new();
        }
        let pending = std::mem::take(&mut self.fullscreen_pending);
        if self.center_visible || self.is_effective_dnd() {
            return Vec::new();
        }
        let mut resumed = Vec::new();
        for id in pending {
            let Some(record) = self.records.get_mut(&id) else {
                continue;
            };
            if record.unread && now_ms.saturating_sub(record.updated_epoch_ms) <= 15_000 {
                record.toast_visible = true;
                self.toast_queue.insert(0, id);
                resumed.push((id, record.effective_timeout_ms));
            }
        }
        resumed
    }

    pub fn visible_toast_ids(&self) -> Vec<u32> {
        let cap = self.config.max_visible_toasts;
        self.toast_queue
            .iter()
            .copied()
            .filter(|id| self.records.get(id).is_some_and(|r| r.toast_visible))
            .take(cap)
            .collect()
    }

    pub fn overflow_toast_count(&self) -> usize {
        let total = self
            .toast_queue
            .iter()
            .filter(|id| self.records.get(id).is_some_and(|r| r.toast_visible))
            .count();
        total.saturating_sub(self.config.max_visible_toasts)
    }

    pub fn prune_expired(&mut self, now_epoch_ms: u64) -> RemovalOutcome {
        let mut out = RemovalOutcome::default();
        let Some(ttl) = self.config.retention_ms() else {
            return out;
        };

        let expired_ids: Vec<u32> = self
            .order_newest_first
            .iter()
            .copied()
            .filter(|id| {
                self.records.get(id).is_some_and(|r| {
                    !r.toast_visible
                        && r.in_center
                        && now_epoch_ms.saturating_sub(r.created_epoch_ms) >= ttl
                })
            })
            .collect();

        for id in expired_ids {
            self.toast_queue.retain(|&x| x != id);
            self.order_newest_first.retain(|&x| x != id);
            if let Some(rec) = self.records.remove(&id) {
                if !rec.restored_from_disk {
                    out.closed_dbus.push((id, CloseReason::Expired));
                }
                out.permanently_removed.push(id);
            }
        }
        out
    }

    pub fn notify(&mut self, incoming: IncomingNotification, now_epoch_ms: u64) -> NotifyOutcome {
        let expired = self.prune_expired(now_epoch_ms);
        let mut closed_ids = expired.closed_dbus;
        let mut evicted_ids = expired.permanently_removed;

        let target_id = self.resolve_target_id(&incoming);
        let replaced_existing = self.records.contains_key(&target_id);

        let existing_created = self.records.get(&target_id).map(|r| r.created_epoch_ms);
        let existing_thumb = self
            .records
            .get(&target_id)
            .and_then(|r| r.thumbnail_path.clone());

        let display_app_name = incoming
            .resolved_app_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let t = incoming.app_name.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .unwrap_or_else(|| "System".to_string());

        let app_icon = if !incoming.app_icon.trim().is_empty() {
            incoming.app_icon.trim().to_string()
        } else if let Some(icon) = incoming
            .resolved_app_icon
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            icon.to_string()
        } else if let Some(NotificationImage::IconName(ref name)) = incoming.hints.image {
            name.trim().to_string()
        } else if let Some(builtin) = fallback_kanso_app_icon(&display_app_name)
            .or_else(|| fallback_kanso_app_icon(&incoming.app_name))
        {
            builtin.to_string()
        } else {
            String::new()
        };

        let group_key = incoming
            .hints
            .desktop_entry
            .as_deref()
            .map(|s| s.trim().strip_suffix(".desktop").unwrap_or(s.trim()))
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| display_app_name.to_ascii_lowercase());

        let has_default_action = incoming.actions.iter().any(|a| a.key == DEFAULT_ACTION_KEY);
        let inline_reply_label = incoming
            .actions
            .iter()
            .find(|a| a.key == INLINE_REPLY_ACTION_KEY)
            .map(|a| {
                incoming
                    .hints
                    .inline_reply_placeholder
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        let l = a.label.trim();
                        (!l.is_empty()).then(|| l.to_string())
                    })
                    .unwrap_or_else(|| "Reply...".to_string())
            });

        let (body_markup, body_plain) = sanitize_notification_body(&incoming.body);
        let effective_timeout_ms =
            self.compute_effective_timeout_ms(incoming.hints.urgency, incoming.expire_timeout_ms);

        let is_critical = incoming.hints.urgency == Urgency::Critical;
        let suppressed_by_dnd =
            self.is_effective_dnd() && !(is_critical && self.config.critical_bypasses_dnd);
        let show_toast = !self.center_visible && !suppressed_by_dnd;
        let in_center = !incoming.hints.transient;
        let unread = in_center && !self.center_visible;
        self.fullscreen_pending.retain(|&id| id != target_id);
        if unread && suppressed_by_dnd && !self.dnd && self.external_inhibit_reasons().is_empty() {
            self.fullscreen_pending.push(target_id);
            if self.fullscreen_pending.len() > self.config.max_visible_toasts {
                self.fullscreen_pending.remove(0);
            }
        }

        let record = NotificationRecord {
            id: target_id,
            app_name: incoming.app_name,
            display_app_name,
            app_icon,
            summary: incoming.summary.trim().to_string(),
            body_raw: incoming.body,
            body_markup,
            body_plain,
            actions: incoming.actions,
            has_default_action,
            inline_reply_label,
            hints: incoming.hints,
            effective_timeout_ms,
            created_epoch_ms: existing_created.unwrap_or(now_epoch_ms),
            updated_epoch_ms: now_epoch_ms,
            archived_epoch_ms: None,
            toast_visible: show_toast,
            in_center,
            unread,
            restored_from_disk: false,
            thumbnail_path: existing_thumb,
            group_key,
        };

        // Transient arriving while suppressed (DND / inhibited / Center open):
        // move straight into Session Archive so it's inspectable this session without entering Active Center.
        if !record.toast_visible && !record.in_center {
            if replaced_existing {
                self.records.remove(&target_id);
                self.order_newest_first.retain(|&id| id != target_id);
                self.toast_queue.retain(|&id| id != target_id);
            }
            if self.config.archive_enabled {
                let ev = self.push_into_archive(record, now_epoch_ms);
                evicted_ids.extend(ev);
            } else {
                evicted_ids.push(target_id);
            }
            closed_ids.push((target_id, CloseReason::Expired));
            return NotifyOutcome {
                id: target_id,
                replaced_existing,
                show_toast: false,
                timeout_ms: 0,
                closed_ids,
                evicted_ids,
            };
        }

        // If the same ID was somehow in archive, remove old archive copy before re-inserting active.
        self.archive_records.remove(&target_id);
        self.archive_order_newest_first.retain(|&x| x != target_id);

        self.records.insert(target_id, record);
        self.order_newest_first.retain(|&id| id != target_id);
        self.order_newest_first.insert(0, target_id);

        if show_toast {
            if !self.toast_queue.contains(&target_id) {
                self.toast_queue.insert(0, target_id);
            }
        } else {
            self.toast_queue.retain(|&id| id != target_id);
        }

        let lim = self.enforce_history_limits(now_epoch_ms);
        closed_ids.extend(lim.closed_dbus);
        evicted_ids.extend(lim.permanently_removed);

        NotifyOutcome {
            id: target_id,
            replaced_existing,
            show_toast,
            timeout_ms: effective_timeout_ms,
            closed_ids,
            evicted_ids,
        }
    }

    fn resolve_target_id(&mut self, incoming: &IncomingNotification) -> u32 {
        if incoming.replaces_id != 0 && self.records.contains_key(&incoming.replaces_id) {
            return incoming.replaces_id;
        }
        if let Some(ref sync_tag) = incoming.hints.synchronous {
            if !sync_tag.is_empty() {
                if let Some((&existing_id, _)) = self
                    .records
                    .iter()
                    .find(|(_, r)| r.hints.synchronous.as_deref() == Some(sync_tag.as_str()))
                {
                    return existing_id;
                }
            }
        }
        if incoming.replaces_id != 0 {
            if incoming.replaces_id >= self.next_id {
                self.next_id = incoming.replaces_id.saturating_add(1).max(1);
            }
            return incoming.replaces_id;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn compute_effective_timeout_ms(&self, urgency: Urgency, requested_ms: i32) -> u32 {
        if urgency == Urgency::Critical {
            return self.config.timeout_critical_ms;
        }
        if requested_ms > 0 {
            return (requested_ms as u32).clamp(1500, 60_000);
        }
        // Under the freedesktop `persistence` capability, desktop apps (Telegram, Chrome,
        // Electron, Firefox) commonly pass `expire_timeout = 0` to keep the notification in
        // the Notification Center rather than closing it. Auto-hide the floating toast banner
        // into Active Center using the default urgency timeout instead of sticking forever.
        match urgency {
            Urgency::Low => self.config.timeout_low_ms,
            Urgency::Normal => self.config.timeout_normal_ms,
            Urgency::Critical => self.config.timeout_critical_ms,
        }
    }

    /// Floating toast auto-timeout OR toast `✕`:
    /// - Non-transient: hides the floating banner and keeps the notification in **Active Center**
    ///   (never archives on timeout or toast `✕`).
    /// - Transient: moves into **Session Archive** first (skipping Active Center & disk persistence)
    ///   and emits D-Bus `NotificationClosed`.
    pub fn dismiss_toast_to_center(
        &mut self,
        id: u32,
        reason: CloseReason,
        now_epoch_ms: u64,
    ) -> RemovalOutcome {
        self.toast_queue.retain(|&x| x != id);
        let is_transient = match self.records.get_mut(&id) {
            Some(rec) => {
                rec.toast_visible = false;
                !rec.in_center
            }
            None => return RemovalOutcome::default(),
        };
        if is_transient {
            return self.archive_notification(id, reason, now_epoch_ms, false);
        }
        RemovalOutcome::default()
    }

    /// Dismisses currently visible/queued floating toast banners into Active Center
    /// (keeping non-transient notifications in history, moving transient ones to Session
    /// Archive). When `app` is `Some`, only toasts matching that app (`group_key`,
    /// `display_app_name`, or `app_name`, case-insensitive) are dismissed; all other
    /// notifications and toasts remain untouched.
    pub fn dismiss_toasts_to_center(
        &mut self,
        app: Option<&str>,
        reason: CloseReason,
        now_epoch_ms: u64,
    ) -> (Vec<u32>, RemovalOutcome) {
        self.dismiss_toasts_for_request(app, None, false, reason, now_epoch_ms)
    }

    /// Dismisses matching floating toast banners into Active Center, optionally restricted
    /// to a specific notification `id` and/or gated by the `dismiss_screenshot_toast_on_paste`
    /// preference when `on_paste` is true.
    pub fn dismiss_toasts_for_request(
        &mut self,
        app: Option<&str>,
        target_id: Option<u32>,
        on_paste: bool,
        reason: CloseReason,
        now_epoch_ms: u64,
    ) -> (Vec<u32>, RemovalOutcome) {
        if on_paste && !self.config.dismiss_screenshot_toast_on_paste {
            return (Vec::new(), RemovalOutcome::default());
        }

        let needle = match app {
            Some(raw) => {
                let trimmed = raw.trim().to_ascii_lowercase();
                if trimmed.is_empty() {
                    return (Vec::new(), RemovalOutcome::default());
                }
                Some(trimmed)
            }
            None => None,
        };

        let ids: Vec<u32> = self
            .toast_queue
            .iter()
            .copied()
            .filter(|id| {
                if let Some(expected_id) = target_id {
                    if *id != expected_id {
                        return false;
                    }
                }
                let Some(rec) = self.records.get(id) else {
                    return false;
                };
                if !rec.toast_visible {
                    return false;
                }
                match needle.as_deref() {
                    None => true,
                    Some(n) => {
                        rec.group_key == n
                            || rec.display_app_name.eq_ignore_ascii_case(n)
                            || rec.app_name.eq_ignore_ascii_case(n)
                    }
                }
            })
            .collect();

        let mut out = RemovalOutcome::default();
        for &id in &ids {
            let res = self.dismiss_toast_to_center(id, reason, now_epoch_ms);
            out.closed_dbus.extend(res.closed_dbus);
            out.permanently_removed.extend(res.permanently_removed);
            out.archived_count += res.archived_count;
        }
        (ids, out)
    }

    /// Moves an active notification (floating toast or Active Center) into the in-memory
    /// Session Archive (or permanently deletes if `archive_enabled == false`).
    /// Used for: Right-click / Middle-click on floating toasts, `✕` / Right-click / Middle-click
    /// in Active Center, per-app overflow, and non-resident action completion.
    pub fn archive_notification(
        &mut self,
        id: u32,
        reason: CloseReason,
        now_epoch_ms: u64,
        record_undo: bool,
    ) -> RemovalOutcome {
        let mut out = RemovalOutcome::default();
        self.fullscreen_pending.retain(|&x| x != id);
        self.toast_queue.retain(|&x| x != id);
        self.order_newest_first.retain(|&x| x != id);

        let Some(rec) = self.records.remove(&id) else {
            return out;
        };

        if !rec.restored_from_disk {
            out.closed_dbus.push((id, reason));
        }

        if self.config.archive_enabled {
            let evicted = self.push_into_archive(rec, now_epoch_ms);
            out.permanently_removed.extend(evicted);
            out.archived_count = usize::from(self.archive_records.contains_key(&id));
            if record_undo {
                self.push_undo_batch(vec![id]);
            }
        } else {
            out.permanently_removed.push(id);
        }
        out
    }

    /// App-initiated `CloseNotification(id)` over D-Bus:
    /// Deletes directly (skips Session Archive because the sending app withdrew it as obsolete).
    pub fn close_by_app_call(&mut self, id: u32) -> RemovalOutcome {
        self.delete_active_permanently(id, CloseReason::ClosedByCall)
    }

    /// Permanent deletion of an active notification (bypassing Session Archive).
    pub fn delete_active_permanently(&mut self, id: u32, reason: CloseReason) -> RemovalOutcome {
        let mut out = RemovalOutcome::default();
        self.fullscreen_pending.retain(|&x| x != id);
        self.toast_queue.retain(|&x| x != id);
        self.order_newest_first.retain(|&x| x != id);
        if let Some(rec) = self.records.remove(&id) {
            if !rec.restored_from_disk {
                out.closed_dbus.push((id, reason));
            }
            out.permanently_removed.push(id);
        }
        out
    }

    /// Triggered when the user left-clicks a notification card (`default` action):
    /// Emits activation/action without archiving non-transient notifications — keeps them
    /// in Active Center (marked read, hiding any floating toast). Transient notifications
    /// still move into Session Archive since they never live in Active Center.
    pub fn complete_default_action(
        &mut self,
        id: u32,
        from_toast: bool,
        now_epoch_ms: u64,
    ) -> RemovalOutcome {
        let in_center = match self.records.get_mut(&id) {
            Some(rec) => {
                if from_toast {
                    self.toast_queue.retain(|&x| x != id);
                    rec.toast_visible = false;
                }
                rec.unread = false;
                rec.in_center
            }
            None => return RemovalOutcome::default(),
        };
        if in_center {
            RemovalOutcome::default()
        } else {
            self.archive_notification(id, CloseReason::Dismissed, now_epoch_ms, false)
        }
    }

    /// Triggered after an explicit action button / inline reply is invoked.
    /// Keeps notification alive in Active Center if `resident == true`;
    /// otherwise moves it into Session Archive.
    pub fn complete_action(
        &mut self,
        id: u32,
        from_toast: bool,
        now_epoch_ms: u64,
    ) -> RemovalOutcome {
        let resident = self.records.get(&id).is_some_and(|r| r.hints.resident);
        if resident {
            if from_toast {
                self.toast_queue.retain(|&x| x != id);
                if let Some(rec) = self.records.get_mut(&id) {
                    rec.toast_visible = false;
                    rec.unread = false;
                }
            }
            return RemovalOutcome::default();
        }
        self.archive_notification(id, CloseReason::Dismissed, now_epoch_ms, false)
    }

    pub fn archive_group(&mut self, group_key: &str, now_epoch_ms: u64) -> RemovalOutcome {
        let needle = group_key.trim().to_ascii_lowercase();
        let ids: Vec<u32> = self
            .order_newest_first
            .iter()
            .copied()
            .filter(|id| {
                self.records.get(id).is_some_and(|r| {
                    r.group_key == needle
                        || r.display_app_name.eq_ignore_ascii_case(&needle)
                        || r.app_name.eq_ignore_ascii_case(&needle)
                })
            })
            .collect();
        self.expanded_groups.remove(&needle);

        let mut out = RemovalOutcome::default();
        let mut archived_batch = Vec::with_capacity(ids.len());
        // Archive oldest-first so newest ends up at top of Session Archive.
        for id in ids.into_iter().rev() {
            let res = self.archive_notification(id, CloseReason::Dismissed, now_epoch_ms, false);
            out.closed_dbus.extend(res.closed_dbus);
            out.permanently_removed.extend(res.permanently_removed);
            if self.archive_records.contains_key(&id) {
                archived_batch.push(id);
            }
        }
        out.archived_count = archived_batch.len();
        if !archived_batch.is_empty() {
            self.push_undo_batch(archived_batch);
        }
        out
    }

    pub fn archive_all(&mut self, now_epoch_ms: u64) -> RemovalOutcome {
        let ids = std::mem::take(&mut self.order_newest_first);
        self.toast_queue.clear();
        self.expanded_groups.clear();

        let mut out = RemovalOutcome::default();
        let mut archived_batch = Vec::with_capacity(ids.len());
        // Archive oldest-first so newest ends up at top of Session Archive.
        for id in ids.into_iter().rev() {
            if let Some(rec) = self.records.remove(&id) {
                if !rec.restored_from_disk {
                    out.closed_dbus.push((id, CloseReason::Dismissed));
                }
                if self.config.archive_enabled {
                    let evicted = self.push_into_archive(rec, now_epoch_ms);
                    out.permanently_removed.extend(evicted);
                    if self.archive_records.contains_key(&id) {
                        archived_batch.push(id);
                    }
                } else {
                    out.permanently_removed.push(id);
                }
            }
        }
        out.archived_count = archived_batch.len();
        if !archived_batch.is_empty() {
            self.push_undo_batch(archived_batch);
        }
        out
    }

    pub fn clear_group_permanently(&mut self, group_key: &str) -> RemovalOutcome {
        let needle = group_key.trim().to_ascii_lowercase();
        let ids: Vec<u32> = self
            .order_newest_first
            .iter()
            .copied()
            .filter(|id| {
                self.records.get(id).is_some_and(|r| {
                    r.group_key == needle
                        || r.display_app_name.eq_ignore_ascii_case(&needle)
                        || r.app_name.eq_ignore_ascii_case(&needle)
                })
            })
            .collect();
        self.expanded_groups.remove(&needle);

        let mut out = RemovalOutcome::default();
        for id in ids {
            let res = self.delete_active_permanently(id, CloseReason::Dismissed);
            out.closed_dbus.extend(res.closed_dbus);
            out.permanently_removed.extend(res.permanently_removed);
        }
        out
    }

    pub fn clear_all_permanently(&mut self) -> RemovalOutcome {
        let ids = std::mem::take(&mut self.order_newest_first);
        self.toast_queue.clear();
        self.expanded_groups.clear();

        let mut out = RemovalOutcome::default();
        for id in ids {
            if let Some(rec) = self.records.remove(&id) {
                if !rec.restored_from_disk {
                    out.closed_dbus.push((id, CloseReason::Dismissed));
                }
                out.permanently_removed.push(id);
            }
        }
        out
    }

    pub fn delete_from_archive(&mut self, id: u32) -> Option<u32> {
        self.archive_order_newest_first.retain(|&x| x != id);
        self.archive_records.remove(&id).map(|_| id)
    }

    pub fn clear_archive(&mut self) -> Vec<u32> {
        let ids = std::mem::take(&mut self.archive_order_newest_first);
        self.archive_records.clear();
        self.undo_stack.clear();
        ids
    }

    /// Restores an archived notification back into Active Center (marked read & read-only
    /// since D-Bus was already closed when it was archived).
    pub fn restore_from_archive(&mut self, id: u32) -> bool {
        let Some(mut rec) = self.archive_records.remove(&id) else {
            return false;
        };
        self.archive_order_newest_first.retain(|&x| x != id);

        rec.archived_epoch_ms = None;
        rec.toast_visible = false;
        rec.in_center = true;
        rec.unread = false;
        rec.restored_from_disk = true;
        rec.hints.transient = false;
        rec.actions.clear();
        rec.has_default_action = false;
        rec.inline_reply_label = None;

        self.records.insert(id, rec);
        self.order_newest_first.retain(|&x| x != id);
        self.order_newest_first.insert(0, id);
        // Re-sort active feed by updated_epoch_ms descending so restored items sit in natural order.
        self.order_newest_first.sort_by(|a, b| {
            let ta = self.records.get(a).map_or(0, |r| r.updated_epoch_ms);
            let tb = self.records.get(b).map_or(0, |r| r.updated_epoch_ms);
            tb.cmp(&ta)
        });
        true
    }

    /// Restores the most recently archived single notification or Clear All / Clear Group batch.
    pub fn undo_last_archive(&mut self) -> Vec<u32> {
        while let Some(batch) = self.undo_stack.pop() {
            let mut restored = Vec::new();
            for id in batch {
                if self.restore_from_archive(id) {
                    restored.push(id);
                }
            }
            if !restored.is_empty() {
                return restored;
            }
        }
        Vec::new()
    }

    fn push_undo_batch(&mut self, ids: Vec<u32>) {
        if ids.is_empty() {
            return;
        }
        self.undo_stack.push(ids);
        if self.undo_stack.len() > 24 {
            self.undo_stack.remove(0);
        }
    }

    fn push_into_archive(&mut self, mut rec: NotificationRecord, now_epoch_ms: u64) -> Vec<u32> {
        let id = rec.id;
        let mut evicted = Vec::new();

        // Deduplicate synchronous tags inside archive (e.g. rapid OSD updates) so archive stays clean.
        if let Some(ref sync_tag) = rec.hints.synchronous {
            if !sync_tag.is_empty() {
                let dup_ids: Vec<u32> = self
                    .archive_records
                    .iter()
                    .filter(|(_, r)| r.hints.synchronous.as_deref() == Some(sync_tag.as_str()))
                    .map(|(&dup_id, _)| dup_id)
                    .collect();
                for dup_id in dup_ids {
                    self.archive_records.remove(&dup_id);
                    self.archive_order_newest_first.retain(|&x| x != dup_id);
                    if dup_id != id {
                        evicted.push(dup_id);
                    }
                }
            }
        }

        rec.toast_visible = false;
        rec.in_center = false;
        rec.unread = false;
        rec.restored_from_disk = true;
        rec.archived_epoch_ms = Some(now_epoch_ms);
        rec.actions.clear();
        rec.has_default_action = false;
        rec.inline_reply_label = None;

        self.archive_records.insert(id, rec);
        self.archive_order_newest_first.retain(|&x| x != id);
        self.archive_order_newest_first.insert(0, id);
        evicted.extend(self.enforce_archive_limit());
        evicted
    }

    fn enforce_archive_limit(&mut self) -> Vec<u32> {
        let mut evicted = Vec::new();
        let max = self.config.max_archive;
        while self.archive_order_newest_first.len() > max {
            if let Some(oldest_id) = self.archive_order_newest_first.pop() {
                if self.archive_records.remove(&oldest_id).is_some() {
                    evicted.push(oldest_id);
                }
            } else {
                break;
            }
        }
        evicted
    }

    fn enforce_history_limits(&mut self, now_epoch_ms: u64) -> RemovalOutcome {
        let mut out = RemovalOutcome::default();

        // 1. Per-app active cap (default: 20 per app — Windows 11 parity).
        let max_per_app = self.config.max_per_app_history;
        let mut counts_by_group: HashMap<String, usize> = HashMap::new();
        let mut per_app_overflow: Vec<u32> = Vec::new();
        for &id in &self.order_newest_first {
            let Some(rec) = self.records.get(&id) else {
                continue;
            };
            if !rec.in_center {
                continue;
            }
            let count = counts_by_group.entry(rec.group_key.clone()).or_insert(0);
            *count += 1;
            if *count > max_per_app {
                per_app_overflow.push(id);
            }
        }
        for id in per_app_overflow {
            let res = self.archive_notification(id, CloseReason::Expired, now_epoch_ms, false);
            out.closed_dbus.extend(res.closed_dbus);
            out.permanently_removed.extend(res.permanently_removed);
        }

        // 2. Global active cap (default: 150 across all apps).
        let max_total = self.config.max_total_history;
        while self.records.values().filter(|r| r.in_center).count() > max_total {
            let oldest = self
                .order_newest_first
                .iter()
                .rev()
                .copied()
                .find(|id| self.records.get(id).is_some_and(|r| r.in_center));
            let Some(id) = oldest else {
                break;
            };
            let res = self.archive_notification(id, CloseReason::Expired, now_epoch_ms, false);
            out.closed_dbus.extend(res.closed_dbus);
            out.permanently_removed.extend(res.permanently_removed);
        }

        out
    }

    pub fn toggle_group_expanded(&mut self, group_key: &str) -> bool {
        if self.expanded_groups.contains(group_key) {
            self.expanded_groups.remove(group_key);
            false
        } else {
            self.expanded_groups.insert(group_key.to_string());
            true
        }
    }

    pub fn is_group_expanded(&self, group_key: &str) -> bool {
        self.expanded_groups.contains(group_key)
    }

    pub fn build_center_groups(&self) -> Vec<CenterGroup> {
        let mut groups: Vec<CenterGroup> = Vec::new();
        let mut index_by_key: HashMap<String, usize> = HashMap::new();

        for &id in &self.order_newest_first {
            let Some(rec) = self.records.get(&id) else {
                continue;
            };
            if !rec.in_center {
                continue;
            }
            if let Some(&idx) = index_by_key.get(&rec.group_key) {
                groups[idx].ids.push(id);
                if groups[idx].app_icon.trim().is_empty() && !rec.app_icon.trim().is_empty() {
                    groups[idx].app_icon = rec.app_icon.clone();
                }
            } else {
                let idx = groups.len();
                index_by_key.insert(rec.group_key.clone(), idx);
                groups.push(CenterGroup {
                    group_key: rec.group_key.clone(),
                    display_app_name: rec.display_app_name.clone(),
                    app_icon: rec.app_icon.clone(),
                    ids: vec![id],
                    expanded: self.expanded_groups.contains(&rec.group_key),
                    latest_epoch_ms: rec.updated_epoch_ms,
                });
            }
        }

        groups
    }

    pub fn state_snapshot(&self) -> StateSnapshot {
        let total_count = self.records.values().filter(|r| r.in_center).count();
        let unread_count = self
            .records
            .values()
            .filter(|r| r.in_center && r.unread)
            .count();
        let inhibit_reasons = self.active_inhibit_reasons();
        let inhibited = !inhibit_reasons.is_empty();
        StateSnapshot {
            visible: self.center_visible,
            unread_count,
            total_count,
            archive_count: self.archive_records.len(),
            dnd: self.dnd,
            inhibited,
            effective_dnd: self.dnd || inhibited,
            fullscreen_active: self.focus.fullscreen_active(),
            wayfire_state: self.wayfire_state.as_str().to_owned(),
            focused_output: self.focus.output.clone(),
            inhibit_reasons,
            visible_toast_count: self.visible_toast_ids().len(),
            overflow_toast_count: self.overflow_toast_count(),
        }
    }

    fn prune_orphans(&mut self) {
        let stale: Vec<u32> = self
            .records
            .iter()
            .filter(|(_, r)| !r.in_center && !r.toast_visible)
            .map(|(&id, _)| id)
            .collect();
        for id in stale {
            self.records.remove(&id);
            self.order_newest_first.retain(|&x| x != id);
        }
    }
}

pub fn format_relative_time(created_epoch_ms: u64, now_epoch_ms: u64) -> String {
    let diff_secs = now_epoch_ms.saturating_sub(created_epoch_ms) / 1000;
    if diff_secs < 45 {
        "Just now".to_string()
    } else if diff_secs < 3600 {
        let mins = (diff_secs / 60).max(1);
        format!("{mins}m ago")
    } else if diff_secs < 86_400 {
        let hrs = diff_secs / 3600;
        format!("{hrs}h ago")
    } else if diff_secs < 172_800 {
        "Yesterday".to_string()
    } else {
        let days = diff_secs / 86_400;
        format!("{days}d ago")
    }
}

/// Short form of a relative age for a space-constrained notification header.
pub fn compact_relative_time(age: &str) -> &str {
    match age {
        "Yesterday" => "1d",
        "Just now" => "now",
        other => other.strip_suffix(" ago").unwrap_or(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_incoming(app: &str, summary: &str, urgency: Urgency) -> IncomingNotification {
        IncomingNotification {
            app_name: app.to_string(),
            resolved_app_name: None,
            resolved_app_icon: None,
            replaces_id: 0,
            app_icon: String::new(),
            summary: summary.to_string(),
            body: "Hello world".to_string(),
            actions: vec![],
            hints: NotificationHints {
                urgency,
                ..NotificationHints::default()
            },
            expire_timeout_ms: -1,
        }
    }

    #[test]
    fn timeout_and_toast_close_keep_persistent_in_active_center_not_archive() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let out = store.notify(sample_incoming("Telegram", "Hi", Urgency::Normal), 1_000);
        assert!(out.show_toast);
        assert_eq!(store.visible_toast_ids(), vec![out.id]);

        // Auto-timeout keeps notification in Active Center (NOT Archive!)
        let res = store.dismiss_toast_to_center(out.id, CloseReason::Expired, 7_000);
        assert!(res.closed_dbus.is_empty());
        assert!(store.visible_toast_ids().is_empty());
        assert_eq!(store.state_snapshot().total_count, 1);
        assert_eq!(store.state_snapshot().unread_count, 1);
        assert_eq!(store.state_snapshot().archive_count, 0);

        // Archiving (Right-click / Middle-click / Center X) moves to Session Archive
        let arch = store.archive_notification(out.id, CloseReason::Dismissed, 8_000, true);
        assert_eq!(arch.closed_dbus, vec![(out.id, CloseReason::Dismissed)]);
        assert_eq!(store.state_snapshot().total_count, 0);
        assert_eq!(store.state_snapshot().archive_count, 1);
        assert!(store.get_archived(out.id).is_some());

        // Ctrl+Z undo restores back to Active Center (read, restored_from_disk=true)
        let restored = store.undo_last_archive();
        assert_eq!(restored, vec![out.id]);
        assert_eq!(store.state_snapshot().total_count, 1);
        assert_eq!(store.state_snapshot().unread_count, 0);
        assert_eq!(store.state_snapshot().archive_count, 0);
        assert!(store.get(out.id).unwrap().restored_from_disk);
    }

    #[test]
    fn transient_moves_into_session_archive_on_expiry_and_when_suppressed() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let mut inc = sample_incoming("OSD", "Brightness 70%", Urgency::Normal);
        inc.hints.transient = true;
        let out = store.notify(inc, 1_000);
        assert!(out.show_toast);
        assert_eq!(store.state_snapshot().total_count, 0);

        // Expiry moves transient into Session Archive (not Active Center, not deleted immediately)
        let res = store.dismiss_toast_to_center(out.id, CloseReason::Expired, 5_000);
        assert_eq!(res.closed_dbus, vec![(out.id, CloseReason::Expired)]);
        assert!(store.get(out.id).is_none());
        assert_eq!(store.state_snapshot().archive_count, 1);
        assert!(store.get_archived(out.id).is_some());

        // Transient arriving during DND also moves directly into Session Archive
        store.set_dnd(true);
        let mut inc2 = sample_incoming("OSD", "Mic muted", Urgency::Normal);
        inc2.hints.transient = true;
        let out2 = store.notify(inc2, 6_000);
        assert!(!out2.show_toast);
        assert_eq!(store.state_snapshot().total_count, 0);
        assert_eq!(store.state_snapshot().archive_count, 2);
        assert!(store.get_archived(out2.id).is_some());
    }

    #[test]
    fn per_app_cap_rolls_oldest_of_same_app_into_archive_without_starving_others() {
        let cfg = NotificationsConfig {
            max_per_app_history: 5,
            max_total_history: 50,
            ..NotificationsConfig::default()
        };
        let mut store = NotificationStore::new(cfg);
        let other = store.notify(
            sample_incoming("Email", "Important", Urgency::Normal),
            1_000,
        );

        let mut chat_ids = Vec::new();
        for i in 0..7 {
            let o = store.notify(
                sample_incoming("Chat", &format!("Msg {i}"), Urgency::Normal),
                2_000 + i * 100,
            );
            chat_ids.push(o.id);
        }

        // Email notification must survive untouched; Chat capped at 5 active + 2 rolled to archive
        assert!(store.get(other.id).is_some());
        assert_eq!(store.state_snapshot().total_count, 6);
        assert_eq!(store.state_snapshot().archive_count, 2);
        assert!(store.get_archived(chat_ids[0]).is_some());
        assert!(store.get_archived(chat_ids[1]).is_some());
    }

    #[test]
    fn ttl_prunes_expired_active_notifications_directly_not_to_archive() {
        let mut store = NotificationStore::new(NotificationsConfig::default()); // 72h TTL
        let t0 = 1_000_000_000u64;
        let old = store.notify(sample_incoming("App", "Old", Urgency::Normal), t0);
        store.dismiss_toast_to_center(old.id, CloseReason::Expired, t0 + 6_000);

        let after_73h = t0 + 73 * 3_600_000;
        let fresh = store.notify(sample_incoming("App", "Fresh", Urgency::Normal), after_73h);
        assert!(store.get(old.id).is_none());
        assert!(store.get_archived(old.id).is_none());
        assert!(store.get(fresh.id).is_some());
        assert_eq!(store.state_snapshot().total_count, 1);
    }

    #[test]
    fn app_close_notification_deletes_directly_skipping_archive() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let n = store.notify(sample_incoming("Telegram", "Ping", Urgency::Normal), 1_000);
        let res = store.close_by_app_call(n.id);
        assert_eq!(res.closed_dbus, vec![(n.id, CloseReason::ClosedByCall)]);
        assert_eq!(res.permanently_removed, vec![n.id]);
        assert_eq!(store.state_snapshot().total_count, 0);
        assert_eq!(store.state_snapshot().archive_count, 0);
    }

    #[test]
    fn archive_all_and_undo_restores_entire_batch() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let a = store.notify(sample_incoming("AppA", "One", Urgency::Normal), 1_000);
        let b = store.notify(sample_incoming("AppB", "Two", Urgency::Normal), 2_000);
        let arch = store.archive_all(3_000);
        assert_eq!(arch.closed_dbus.len(), 2);
        assert_eq!(store.state_snapshot().total_count, 0);
        assert_eq!(store.state_snapshot().archive_count, 2);

        let restored = store.undo_last_archive();
        assert_eq!(restored.len(), 2);
        assert!(store.get(a.id).is_some());
        assert!(store.get(b.id).is_some());
        assert_eq!(store.state_snapshot().archive_count, 0);
    }

    #[test]
    fn dnd_and_inhibitors_suppress_normal_but_allow_critical() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        store.inhibit("screen-share", "Screen sharing");
        store.inhibit("screen-share", "Screen sharing");
        assert!(store.is_inhibited());
        assert!(store.is_effective_dnd());

        let normal = store.notify(sample_incoming("Chat", "Ping", Urgency::Normal), 1_000);
        assert!(!normal.show_toast);
        assert_eq!(store.state_snapshot().unread_count, 1);

        let crit = store.notify(sample_incoming("Battery", "3%", Urgency::Critical), 2_000);
        assert!(crit.show_toast);

        store.uninhibit("screen-share", false);
        assert!(store.is_inhibited());
        store.uninhibit("screen-share", false);
        assert!(!store.is_inhibited());
    }

    #[test]
    fn fullscreen_auto_dnd_and_grouping_work_cleanly() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let fullscreen = Focus::from_snapshot(
            &serde_json::json!([{"id":1, "activated":true, "mapped":true, "fullscreen":true, "type":"toplevel"}]),
            &serde_json::json!({"info":{"name":"DP-1"}}),
        )
        .unwrap();
        assert!(store.apply_wayfire_update(Update::Ready(fullscreen)));
        let n1 = store.notify(sample_incoming("Telegram", "Msg 1", Urgency::Normal), 1_000);
        let n2 = store.notify(sample_incoming("Telegram", "Msg 2", Urgency::Normal), 2_000);
        let n3 = store.notify(sample_incoming("Firefox", "Done", Urgency::Normal), 3_000);
        assert!(!n1.show_toast);
        assert!(!n2.show_toast);

        let groups = store.build_center_groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].display_app_name, "Firefox");
        assert_eq!(groups[0].ids, vec![n3.id]);
        assert_eq!(groups[1].display_app_name, "Telegram");
        assert_eq!(groups[1].ids, vec![n2.id, n1.id]);

        assert!(!groups[1].expanded);
        assert!(store.toggle_group_expanded(&groups[1].group_key));
        assert!(store.build_center_groups()[1].expanded);

        store.apply_wayfire_update(Update::State(State::Disconnected));
        assert!(store.state_snapshot().effective_dnd);
        assert_eq!(store.state_snapshot().wayfire_state, "disconnected");
        assert!(store.apply_wayfire_update(Update::Ready(Focus::default())));
        let snap = store.state_snapshot();
        assert_eq!(snap.wayfire_state, "ready");
        assert!(!snap.effective_dnd);
        assert_eq!(snap.focused_output, None);
    }

    #[test]
    fn fullscreen_delays_recent_alerts_without_changing_manual_dnd() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let game = serde_json::json!({"id":1,"activated":true,"mapped":true,"fullscreen":true,"type":"toplevel"});
        for mode in ["recent", "old", "manual", "center", "share", "withdrawn"] {
            store.apply_wayfire_update(Update::Event(
                serde_json::json!({"event":"view-focused","view":game}),
            ));
            assert!(!store.is_dnd());
            store.set_dnd(mode == "manual");
            let item = store.notify(sample_incoming("Telegram", "Hi", Urgency::Normal), 1000);
            assert!(!item.show_toast);
            match mode {
                "center" => {
                    store.set_center_visible(true, 1100);
                    store.set_center_visible(false, 1200);
                }
                "share" => {
                    store.inhibit("share", "Sharing");
                    store.clear_inhibitors();
                }
                "withdrawn" => {
                    store.close_by_app_call(item.id);
                }
                _ => {}
            }
            let mut minimized = game.clone();
            minimized["minimized"] = serde_json::json!(true);
            assert!(store.apply_wayfire_update(Update::Event(
                serde_json::json!({"event":"view-minimized","view":minimized})
            )));
            assert_eq!(store.is_dnd(), mode == "manual");
            store.set_dnd(false);
            let resumed = store.resume_fullscreen_toasts(if mode == "old" { 17000 } else { 2000 });
            if mode == "recent" {
                assert_eq!(resumed, vec![(item.id, item.timeout_ms)]);
                assert_eq!(store.visible_toast_ids(), vec![item.id]);
            } else {
                assert!(resumed.is_empty(), "{mode}");
            }
            assert!(store.resume_fullscreen_toasts(2100).is_empty());
        }
    }

    #[test]
    fn replaces_id_and_synchronous_tag_update_in_place() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let mut inc = sample_incoming("Volume", "50%", Urgency::Normal);
        inc.hints.synchronous = Some("volume".to_string());
        inc.hints.value = Some(50);
        let first = store.notify(inc, 1_000);

        let mut inc2 = sample_incoming("Volume", "60%", Urgency::Normal);
        inc2.hints.synchronous = Some("volume".to_string());
        inc2.hints.value = Some(60);
        let second = store.notify(inc2, 2_000);

        assert_eq!(first.id, second.id);
        assert!(second.replaced_existing);
        assert_eq!(store.get(first.id).unwrap().hints.value, Some(60));
    }

    #[test]
    fn default_left_click_keeps_non_transient_in_active_center_not_archive() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let mut inc = sample_incoming("Telegram", "New message", Urgency::Normal);
        inc.actions.push(NotificationAction {
            key: DEFAULT_ACTION_KEY.to_string(),
            label: "Open".to_string(),
        });
        let pushed = store.notify(inc, 1_000);
        assert!(pushed.show_toast);

        // Left-clicking toast opens the app, dismisses toast, marks read, and keeps in Active Center
        let out_toast = store.complete_default_action(pushed.id, true, 2_000);
        assert!(out_toast.closed_dbus.is_empty());
        assert_eq!(out_toast.archived_count, 0);
        assert_eq!(store.archive_len(), 0);
        let rec = store.get(pushed.id).expect("must remain in Active Center");
        assert!(!rec.toast_visible);
        assert!(!rec.unread);
        assert!(rec.in_center);

        // Left-clicking in Active Center also never moves to Archive
        let out_center = store.complete_default_action(pushed.id, false, 3_000);
        assert!(out_center.closed_dbus.is_empty());
        assert_eq!(store.archive_len(), 0);
        assert!(store.get(pushed.id).is_some());
    }

    #[test]
    fn app_icon_fallbacks_and_history_hydration_backfill() {
        let mut store = NotificationStore::new(NotificationsConfig::default());

        // 1. notify-send -i <icon-name> sets IconName hint with empty app_icon
        let mut with_hint_icon = sample_incoming("CustomTool", "Done", Urgency::Normal);
        with_hint_icon.hints.image = Some(NotificationImage::IconName("dialog-information".into()));
        let n1 = store.notify(with_hint_icon, 1_000);
        assert_eq!(store.get(n1.id).unwrap().app_icon, "dialog-information");

        // 2. Built-in Kanso helper fallback when both app_icon and desktop lookup are empty
        let n2 = store.notify(
            sample_incoming("Kanso Screenshot", "Saved", Urgency::Normal),
            2_000,
        );
        assert_eq!(store.get(n2.id).unwrap().app_icon, "accessories-screenshot");

        // 3. Hydrating legacy persisted records with empty app_icon backfills built-in & hint icons
        let mut persisted_screenshot = store.get(n2.id).unwrap().clone();
        persisted_screenshot.app_icon.clear();
        let mut persisted_hint = store.get(n1.id).unwrap().clone();
        persisted_hint.app_icon.clear();

        let mut hydrated_store = NotificationStore::new(NotificationsConfig::default());
        hydrated_store.hydrate_persisted(vec![persisted_screenshot, persisted_hint], 3_000);
        assert_eq!(
            hydrated_store.get(n2.id).unwrap().app_icon,
            "accessories-screenshot"
        );
        assert_eq!(
            hydrated_store.get(n1.id).unwrap().app_icon,
            "dialog-information"
        );

        // 4. Group header inherits non-empty app_icon from older record if newest record lacks one
        let mut group_store = NotificationStore::new(NotificationsConfig::default());
        let mut older = sample_incoming("MyApp", "First", Urgency::Normal);
        older.app_icon = "utilities-terminal".to_string();
        group_store.notify(older, 1_000);
        group_store.notify(sample_incoming("MyApp", "Second", Urgency::Normal), 2_000);
        let groups = group_store.build_center_groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].app_icon, "utilities-terminal");
    }

    #[test]
    fn relative_time_formatting() {
        assert_eq!(format_relative_time(100_000, 110_000), "Just now");
        assert_eq!(format_relative_time(0, 120_000), "2m ago");
        assert_eq!(format_relative_time(0, 7_200_000), "2h ago");
        assert_eq!(format_relative_time(0, 90_000_000), "Yesterday");
        assert_eq!(format_relative_time(0, 260_000_000), "3d ago");
        for (elapsed, expected) in [
            (0, "now"),
            (120_000, "2m"),
            (7_200_000, "2h"),
            (90_000_000, "1d"),
            (260_000_000, "3d"),
        ] {
            assert_eq!(
                compact_relative_time(&format_relative_time(0, elapsed)),
                expected
            );
        }
    }

    #[test]
    fn raw_image_metadata_validation_enforces_bounds_alpha_and_stride() {
        // Valid RGBA 10x10
        assert_eq!(
            validate_raw_image_metadata(10, 10, 40, true, 8, 4, 400),
            Some(400)
        );
        // Valid RGB 10x10 with small rowstride padding
        assert_eq!(
            validate_raw_image_metadata(10, 10, 32, false, 8, 3, 9 * 32 + 30),
            Some(9 * 32 + 30)
        );
        // has_alpha mismatch with channels
        assert_eq!(
            validate_raw_image_metadata(10, 10, 40, false, 8, 4, 400),
            None
        );
        assert_eq!(
            validate_raw_image_metadata(10, 10, 30, true, 8, 3, 300),
            None
        );
        // Dimension bounds
        assert_eq!(
            validate_raw_image_metadata(0, 10, 40, true, 8, 4, 400),
            None
        );
        assert_eq!(
            validate_raw_image_metadata(4097, 1, 4097 * 4, true, 8, 4, 4097 * 4),
            None
        );
        // Excessive rowstride padding (> width * channels + 4096)
        assert_eq!(
            validate_raw_image_metadata(10, 2, 40 + 4097, true, 8, 4, 10_000),
            None
        );
        // Short rowstride (< width * channels)
        assert_eq!(
            validate_raw_image_metadata(10, 2, 39, true, 8, 4, 400),
            None
        );
        // Short buffer
        assert_eq!(
            validate_raw_image_metadata(10, 10, 40, true, 8, 4, 399),
            None
        );
    }

    #[test]
    fn dismiss_toasts_by_app_hides_only_matching_toast_and_keeps_history() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let shot1 = store.notify(
            sample_incoming("Kanso Screenshot", "Screenshot copied", Urgency::Normal),
            1_000,
        );
        let chat = store.notify(
            sample_incoming("Telegram", "New message", Urgency::Normal),
            2_000,
        );
        assert_eq!(store.visible_toast_ids(), vec![chat.id, shot1.id]);

        // Dismiss only Kanso Screenshot toasts (case-insensitive)
        let (dismissed, outcome) =
            store.dismiss_toasts_to_center(Some("kanso screenshot"), CloseReason::Dismissed, 3_000);
        assert_eq!(dismissed, vec![shot1.id]);
        assert!(outcome.closed_dbus.is_empty());
        assert_eq!(outcome.archived_count, 0);

        // Only Telegram toast remains visible; Screenshot toast is hidden
        assert_eq!(store.visible_toast_ids(), vec![chat.id]);
        assert!(!store.get(shot1.id).unwrap().toast_visible);
        assert!(store.get(chat.id).unwrap().toast_visible);

        // Screenshot notification still remains in Active Center history (not archived)
        assert!(store.get(shot1.id).unwrap().in_center);
        assert_eq!(store.state_snapshot().total_count, 2);
        assert_eq!(store.state_snapshot().archive_count, 0);

        // Empty/whitespace app filter is a safe no-op
        let (noop, _) = store.dismiss_toasts_to_center(Some("   "), CloseReason::Dismissed, 3_500);
        assert!(noop.is_empty());
        assert_eq!(store.visible_toast_ids(), vec![chat.id]);

        // Subsequent screenshot pops cleanly while first stays in history
        let shot2 = store.notify(
            sample_incoming("Kanso Screenshot", "Screenshot copied", Urgency::Normal),
            4_000,
        );
        assert_eq!(store.visible_toast_ids(), vec![shot2.id, chat.id]);
        assert_eq!(store.state_snapshot().total_count, 3);

        // None filter dismisses all remaining visible toasts while keeping them in history
        let (all_dismissed, _) =
            store.dismiss_toasts_to_center(None, CloseReason::Dismissed, 5_000);
        assert_eq!(all_dismissed, vec![shot2.id, chat.id]);
        assert!(store.visible_toast_ids().is_empty());
        assert_eq!(store.state_snapshot().total_count, 3);
    }

    #[test]
    fn non_critical_zero_expire_timeout_uses_default_banner_timeout() {
        let mut store = NotificationStore::new(NotificationsConfig::default());

        let mut telegram = sample_incoming("Telegram", "New message", Urgency::Normal);
        telegram.expire_timeout_ms = 0;
        let out_normal = store.notify(telegram, 1_000);
        assert_eq!(out_normal.timeout_ms, 6000);

        let mut low = sample_incoming("Sync", "Background done", Urgency::Low);
        low.expire_timeout_ms = 0;
        let out_low = store.notify(low, 2_000);
        assert_eq!(out_low.timeout_ms, 4000);

        let mut explicit = sample_incoming("Kanso Screenshot", "Copied", Urgency::Normal);
        explicit.expire_timeout_ms = 3000;
        let out_explicit = store.notify(explicit, 3_000);
        assert_eq!(out_explicit.timeout_ms, 3000);

        let mut crit = sample_incoming("Power", "Battery 5%", Urgency::Critical);
        crit.expire_timeout_ms = 0;
        let out_crit = store.notify(crit, 4_000);
        assert_eq!(out_crit.timeout_ms, 0);
    }

    #[test]
    fn dismiss_toasts_on_paste_targets_specific_id_and_honors_setting() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let shot1 = store.notify(
            sample_incoming("Kanso Screenshot", "Screenshot 1", Urgency::Normal),
            1_000,
        );
        let shot2 = store.notify(
            sample_incoming("Kanso Screenshot", "Screenshot 2", Urgency::Normal),
            2_000,
        );
        let chat = store.notify(sample_incoming("Telegram", "Ping", Urgency::Normal), 3_000);

        // When enabled (default), on_paste dismisses only the targeted screenshot toast
        // and leaves the notification alive in Active Center (no NotificationClosed).
        let (dismissed, outcome) = store.dismiss_toasts_for_request(
            Some("Kanso Screenshot"),
            Some(shot1.id),
            true,
            CloseReason::Dismissed,
            4_000,
        );
        assert_eq!(dismissed, vec![shot1.id]);
        assert!(outcome.closed_dbus.is_empty());
        assert_eq!(outcome.archived_count, 0);
        assert!(!store.get(shot1.id).unwrap().toast_visible);
        assert!(store.get(shot1.id).unwrap().in_center);
        assert!(store.get(shot2.id).unwrap().toast_visible);
        assert!(store.get(chat.id).unwrap().toast_visible);

        // When disabled in config, on_paste leaves the toast untouched, while explicit
        // non-paste dismissal (used before capturing a new screenshot) still works.
        let cfg = NotificationsConfig {
            dismiss_screenshot_toast_on_paste: false,
            ..NotificationsConfig::default()
        };
        store.update_config(cfg, 4_500);

        let (noop, _) = store.dismiss_toasts_for_request(
            Some("Kanso Screenshot"),
            Some(shot2.id),
            true,
            CloseReason::Dismissed,
            5_000,
        );
        assert!(noop.is_empty());
        assert!(store.get(shot2.id).unwrap().toast_visible);

        let (manual, _) = store.dismiss_toasts_for_request(
            Some("Kanso Screenshot"),
            Some(shot2.id),
            false,
            CloseReason::Dismissed,
            5_500,
        );
        assert_eq!(manual, vec![shot2.id]);
        assert!(!store.get(shot2.id).unwrap().toast_visible);
        assert!(store.get(shot2.id).unwrap().in_center);
    }
}
