use crate::paths::KansoNotificationPaths;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToastCorner {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
}

impl ToastCorner {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BottomRight => "bottom_right",
            Self::TopRight => "top_right",
            Self::BottomLeft => "bottom_left",
            Self::TopLeft => "top_left",
        }
    }

    pub fn is_bottom(self) -> bool {
        matches!(self, Self::BottomRight | Self::BottomLeft)
    }

    pub fn is_right(self) -> bool {
        matches!(self, Self::BottomRight | Self::TopRight)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub schema_version: u32,
    pub toast_corner: ToastCorner,
    pub max_visible_toasts: usize,
    pub timeout_normal_ms: u32,
    pub timeout_low_ms: u32,
    pub timeout_critical_ms: u32,
    pub hover_resume_grace_ms: u32,
    pub critical_bypasses_dnd: bool,
    pub auto_dnd_fullscreen: bool,
    pub auto_dnd_screen_share: bool,
    /// Per-application active Notification Center cap (Windows 11 default: 20).
    pub max_per_app_history: usize,
    /// Global active Notification Center cap across all apps (accepts legacy `max_history`).
    #[serde(alias = "max_history")]
    pub max_total_history: usize,
    /// Active notification time-to-live in hours (default: 72h = 3 days; 0 disables TTL).
    pub retention_hours: u32,
    /// Persist undismissed Active Center notifications across relogin/reboot.
    pub persist_history: bool,
    /// Cache raw `image-data` on disk as a bounded (<=512px) preview plus a small 44x44 PNG
    /// thumbnail (used for persisted history across relogin) instead of keeping raw buffers in RAM.
    pub persist_thumbnails: bool,
    /// Enable in-memory Session Archive (cleared automatically on logout).
    pub archive_enabled: bool,
    /// Max items retained in the in-memory Session Archive before ring-buffer eviction.
    pub max_archive: usize,
    pub center_width_px: i32,
    pub toast_width_px: i32,
    pub center_max_height_ratio: f64,
    pub toast_margin_px: i32,
    pub follow_focused_monitor: bool,
    /// Automatically dismiss floating Kanso Screenshot toast banners once pasted
    /// (keeping the notification available in Notification Center).
    pub dismiss_screenshot_toast_on_paste: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            toast_corner: ToastCorner::BottomRight,
            max_visible_toasts: 3,
            timeout_normal_ms: 6000,
            timeout_low_ms: 4000,
            timeout_critical_ms: 0,
            hover_resume_grace_ms: 2000,
            critical_bypasses_dnd: true,
            auto_dnd_fullscreen: true,
            auto_dnd_screen_share: true,
            max_per_app_history: 20,
            max_total_history: 150,
            retention_hours: 72,
            persist_history: true,
            persist_thumbnails: true,
            archive_enabled: true,
            max_archive: 100,
            center_width_px: 388,
            toast_width_px: 360,
            center_max_height_ratio: 0.78,
            toast_margin_px: 12,
            follow_focused_monitor: true,
            dismiss_screenshot_toast_on_paste: true,
        }
    }
}

impl NotificationsConfig {
    pub fn sanitized(mut self) -> Self {
        if self.schema_version == 0 {
            self.schema_version = 1;
        }
        self.max_visible_toasts = self.max_visible_toasts.clamp(1, 8);
        self.timeout_normal_ms = self.timeout_normal_ms.min(120_000);
        self.timeout_low_ms = self.timeout_low_ms.min(120_000);
        self.timeout_critical_ms = self.timeout_critical_ms.min(120_000);
        self.hover_resume_grace_ms = self.hover_resume_grace_ms.clamp(250, 30_000);
        self.max_per_app_history = self.max_per_app_history.clamp(5, 50);
        self.max_total_history = self.max_total_history.clamp(50, 500);
        self.retention_hours = self.retention_hours.min(720);
        self.max_archive = self.max_archive.clamp(10, 500);
        self.center_width_px = self.center_width_px.clamp(320, 520);
        self.toast_width_px = self.toast_width_px.clamp(280, 480);
        self.center_max_height_ratio = self.center_max_height_ratio.clamp(0.4, 0.92);
        self.toast_margin_px = self.toast_margin_px.clamp(4, 48);
        self
    }

    pub fn retention_ms(&self) -> Option<u64> {
        if self.retention_hours == 0 {
            None
        } else {
            Some(u64::from(self.retention_hours) * 3_600_000)
        }
    }

    pub fn load(paths: &KansoNotificationPaths) -> Self {
        let cfg_path = paths.notifications_config();
        let Ok(raw) = fs::read_to_string(&cfg_path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(cfg) => cfg.sanitized(),
            Err(_) => Self::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_and_sanitization_are_safe() {
        let cfg = NotificationsConfig {
            max_visible_toasts: 99,
            max_per_app_history: 200,
            max_total_history: 10,
            retention_hours: 9999,
            max_archive: 1,
            center_width_px: 100,
            toast_width_px: 999,
            center_max_height_ratio: 2.5,
            ..NotificationsConfig::default()
        }
        .sanitized();
        assert_eq!(cfg.max_visible_toasts, 8);
        assert_eq!(cfg.max_per_app_history, 50);
        assert_eq!(cfg.max_total_history, 50);
        assert_eq!(cfg.retention_hours, 720);
        assert_eq!(cfg.max_archive, 10);
        assert_eq!(cfg.center_width_px, 320);
        assert_eq!(cfg.toast_width_px, 480);
        assert!((cfg.center_max_height_ratio - 0.92).abs() < 1e-6);
    }

    #[test]
    fn loads_partial_and_legacy_json_config_with_defaults() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.notifications_config(),
            r#"{"toast_corner": "top_right", "max_visible_toasts": 4, "max_history": 200}"#,
        )
        .unwrap();
        let cfg = NotificationsConfig::load(&paths);
        assert_eq!(cfg.toast_corner, ToastCorner::TopRight);
        assert_eq!(cfg.max_visible_toasts, 4);
        assert_eq!(cfg.max_total_history, 200);
        assert_eq!(cfg.max_per_app_history, 20);
        assert_eq!(cfg.retention_hours, 72);
        assert!(cfg.persist_history);
        assert!(cfg.archive_enabled);
        assert_eq!(cfg.max_archive, 100);
        assert!(cfg.dismiss_screenshot_toast_on_paste);

        fs::write(
            paths.notifications_config(),
            r#"{"dismiss_screenshot_toast_on_paste": false}"#,
        )
        .unwrap();
        let disabled = NotificationsConfig::load(&paths);
        assert!(!disabled.dismiss_screenshot_toast_on_paste);
    }
}
