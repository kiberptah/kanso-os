use crate::config::NotificationsConfig;
use crate::markup::sanitize_notification_body;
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
    pub toast_visible: bool,
    pub in_center: bool,
    pub unread: bool,
    pub group_key: String,
}

impl NotificationRecord {
    pub fn to_summary_dto(&self) -> NotificationSummaryDto {
        NotificationSummaryDto {
            id: self.id,
            app_name: self.display_app_name.clone(),
            summary: self.summary.clone(),
            body: self.body_plain.clone(),
            urgency: self.hints.urgency,
            unread: self.unread,
            toast_visible: self.toast_visible,
            in_center: self.in_center,
            created_epoch_ms: self.created_epoch_ms,
            has_inline_reply: self.inline_reply_label.is_some(),
            progress: self.hints.value,
            action_count: self.actions.len(),
        }
    }

    pub fn visible_actions(&self) -> Vec<&NotificationAction> {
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
    pub dnd: bool,
    pub inhibited: bool,
    pub effective_dnd: bool,
    pub fullscreen_active: bool,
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
}

#[derive(Debug, Clone)]
pub struct NotificationStore {
    next_id: u32,
    records: HashMap<u32, NotificationRecord>,
    /// Ordered newest-first for center display.
    order_newest_first: Vec<u32>,
    /// Currently active toast IDs, ordered newest-first.
    toast_queue: Vec<u32>,
    expanded_groups: HashSet<String>,
    center_visible: bool,
    dnd: bool,
    fullscreen_active: bool,
    inhibitors: BTreeMap<String, InhibitorInfo>,
    config: NotificationsConfig,
}

impl NotificationStore {
    pub fn new(config: NotificationsConfig) -> Self {
        Self {
            next_id: 1,
            records: HashMap::new(),
            order_newest_first: Vec::new(),
            toast_queue: Vec::new(),
            expanded_groups: HashSet::new(),
            center_visible: false,
            dnd: false,
            fullscreen_active: false,
            inhibitors: BTreeMap::new(),
            config: config.sanitized(),
        }
    }

    pub fn config(&self) -> &NotificationsConfig {
        &self.config
    }

    pub fn update_config(&mut self, config: NotificationsConfig) {
        self.config = config.sanitized();
        self.enforce_history_limit();
    }

    pub fn is_center_visible(&self) -> bool {
        self.center_visible
    }

    pub fn set_center_visible(&mut self, visible: bool) {
        self.center_visible = visible;
        if visible {
            // Opening Notification Center hides floating toasts and marks center items read.
            for id in self.toast_queue.drain(..) {
                if let Some(rec) = self.records.get_mut(&id) {
                    rec.toast_visible = false;
                }
            }
            for rec in self.records.values_mut() {
                if rec.in_center {
                    rec.unread = false;
                }
            }
            self.prune_orphans();
        }
    }

    pub fn is_dnd(&self) -> bool {
        self.dnd
    }

    pub fn set_dnd(&mut self, enabled: bool) {
        self.dnd = enabled;
    }

    pub fn toggle_dnd(&mut self) -> bool {
        self.dnd = !self.dnd;
        self.dnd
    }

    pub fn set_fullscreen_active(&mut self, active: bool) -> bool {
        if self.fullscreen_active == active {
            return false;
        }
        self.fullscreen_active = active;
        true
    }

    pub fn inhibit(&mut self, id: &str, reason: &str) {
        let key = id.trim();
        if key.is_empty() {
            return;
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

    pub fn active_inhibit_reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        for info in self.inhibitors.values() {
            if info.id == "screen-share" && !self.config.auto_dnd_screen_share {
                continue;
            }
            if info.ref_count > 0 {
                reasons.push(info.reason.clone());
            }
        }
        if self.fullscreen_active && self.config.auto_dnd_fullscreen {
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

    pub fn all_records_newest_first(&self) -> Vec<&NotificationRecord> {
        self.order_newest_first
            .iter()
            .filter_map(|id| self.records.get(id))
            .collect()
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

    pub fn notify(&mut self, incoming: IncomingNotification, now_epoch_ms: u64) -> NotifyOutcome {
        let mut closed_ids = Vec::new();
        let target_id = self.resolve_target_id(&incoming);
        let replaced_existing = self.records.contains_key(&target_id);

        let existing_created = self.records.get(&target_id).map(|r| r.created_epoch_ms);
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
        } else {
            incoming.resolved_app_icon.clone().unwrap_or_default()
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
            toast_visible: show_toast,
            in_center,
            unread,
            group_key,
        };

        // If transient and suppressed (neither toast nor center), don't store it and report expired.
        if !record.toast_visible && !record.in_center {
            if replaced_existing {
                self.records.remove(&target_id);
                self.order_newest_first.retain(|&id| id != target_id);
                self.toast_queue.retain(|&id| id != target_id);
            }
            closed_ids.push((target_id, CloseReason::Expired));
            return NotifyOutcome {
                id: target_id,
                replaced_existing,
                show_toast: false,
                timeout_ms: 0,
                closed_ids,
            };
        }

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

        closed_ids.extend(self.enforce_history_limit());

        NotifyOutcome {
            id: target_id,
            replaced_existing,
            show_toast,
            timeout_ms: effective_timeout_ms,
            closed_ids,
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
        if requested_ms == 0 {
            return 0;
        }
        if requested_ms > 0 {
            return (requested_ms as u32).clamp(1500, 60_000);
        }
        match urgency {
            Urgency::Low => self.config.timeout_low_ms,
            Urgency::Normal => self.config.timeout_normal_ms,
            Urgency::Critical => self.config.timeout_critical_ms,
        }
    }

    /// Decision 1A: Dismisses a floating toast banner into Notification Center history.
    /// If the notification is `transient` (not kept in Center), it is removed and closed.
    pub fn dismiss_toast_to_center(
        &mut self,
        id: u32,
        reason: CloseReason,
    ) -> Option<(u32, CloseReason)> {
        self.toast_queue.retain(|&x| x != id);
        let remove = {
            let rec = self.records.get_mut(&id)?;
            rec.toast_visible = false;
            !rec.in_center
        };
        if remove {
            self.records.remove(&id);
            self.order_newest_first.retain(|&x| x != id);
            return Some((id, reason));
        }
        None
    }

    /// Permanent deletion (Middle-click on floating toast, or `✕` inside Notification Center).
    pub fn delete_notification(
        &mut self,
        id: u32,
        reason: CloseReason,
    ) -> Option<(u32, CloseReason)> {
        self.toast_queue.retain(|&x| x != id);
        self.order_newest_first.retain(|&x| x != id);
        self.records.remove(&id).map(|_| (id, reason))
    }

    /// Triggered after an action button / default click / inline reply is invoked.
    /// Keeps notification alive if `resident == true`; otherwise dismisses/removes it.
    pub fn complete_action(&mut self, id: u32, from_toast: bool) -> Option<(u32, CloseReason)> {
        let resident = self.records.get(&id).is_some_and(|r| r.hints.resident);
        if resident {
            if from_toast {
                self.toast_queue.retain(|&x| x != id);
                if let Some(rec) = self.records.get_mut(&id) {
                    rec.toast_visible = false;
                    rec.unread = false;
                }
            }
            return None;
        }
        self.delete_notification(id, CloseReason::Dismissed)
    }

    pub fn clear_group(&mut self, group_key: &str) -> Vec<(u32, CloseReason)> {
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
        ids.into_iter()
            .filter_map(|id| self.delete_notification(id, CloseReason::Dismissed))
            .collect()
    }

    pub fn clear_all(&mut self) -> Vec<(u32, CloseReason)> {
        let ids = std::mem::take(&mut self.order_newest_first);
        self.toast_queue.clear();
        self.expanded_groups.clear();
        let mut closed = Vec::with_capacity(ids.len());
        for id in ids {
            if self.records.remove(&id).is_some() {
                closed.push((id, CloseReason::Dismissed));
            }
        }
        closed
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
            dnd: self.dnd,
            inhibited,
            effective_dnd: self.dnd || inhibited,
            fullscreen_active: self.fullscreen_active,
            inhibit_reasons,
            visible_toast_count: self.visible_toast_ids().len(),
            overflow_toast_count: self.overflow_toast_count(),
        }
    }

    fn enforce_history_limit(&mut self) -> Vec<(u32, CloseReason)> {
        let mut closed = Vec::new();
        let max = self.config.max_history;
        while self.records.values().filter(|r| r.in_center).count() > max {
            let oldest = self
                .order_newest_first
                .iter()
                .rev()
                .copied()
                .find(|id| self.records.get(id).is_some_and(|r| r.in_center));
            let Some(id) = oldest else {
                break;
            };
            if let Some(c) = self.delete_notification(id, CloseReason::Expired) {
                closed.push(c);
            }
        }
        closed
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
    fn dismiss_toast_keeps_persistent_notification_in_center() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let out = store.notify(sample_incoming("Telegram", "Hi", Urgency::Normal), 1_000);
        assert!(out.show_toast);
        assert_eq!(store.visible_toast_ids(), vec![out.id]);
        assert_eq!(store.state_snapshot().unread_count, 1);

        // Decision 1A: clicking X on toast hides toast, keeps item in Center
        let closed = store.dismiss_toast_to_center(out.id, CloseReason::Dismissed);
        assert!(closed.is_none());
        assert!(store.visible_toast_ids().is_empty());
        assert_eq!(store.state_snapshot().total_count, 1);
        assert_eq!(store.state_snapshot().unread_count, 1);

        // Permanent deletion (middle click or Center X) removes completely
        let deleted = store.delete_notification(out.id, CloseReason::Dismissed);
        assert_eq!(deleted, Some((out.id, CloseReason::Dismissed)));
        assert_eq!(store.state_snapshot().total_count, 0);
    }

    #[test]
    fn transient_notification_never_enters_center() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        let mut inc = sample_incoming("OSD", "Brightness 70%", Urgency::Normal);
        inc.hints.transient = true;
        let out = store.notify(inc, 1_000);
        assert!(out.show_toast);
        assert_eq!(store.state_snapshot().total_count, 0);

        let closed = store.dismiss_toast_to_center(out.id, CloseReason::Expired);
        assert_eq!(closed, Some((out.id, CloseReason::Expired)));
        assert!(store.get(out.id).is_none());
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

        // Ref-counted uninhibit requires 2 releases unless all=true
        store.uninhibit("screen-share", false);
        assert!(store.is_inhibited());
        store.uninhibit("screen-share", false);
        assert!(!store.is_inhibited());
    }

    #[test]
    fn fullscreen_auto_dnd_and_grouping_work_cleanly() {
        let mut store = NotificationStore::new(NotificationsConfig::default());
        store.set_fullscreen_active(true);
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
    fn relative_time_formatting() {
        assert_eq!(format_relative_time(100_000, 110_000), "Just now");
        assert_eq!(format_relative_time(0, 120_000), "2m ago");
        assert_eq!(format_relative_time(0, 7_200_000), "2h ago");
        assert_eq!(format_relative_time(0, 90_000_000), "Yesterday");
        assert_eq!(format_relative_time(0, 260_000_000), "3d ago");
    }
}
