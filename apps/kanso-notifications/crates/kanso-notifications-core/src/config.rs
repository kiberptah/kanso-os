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
    pub max_history: usize,
    pub center_width_px: i32,
    pub toast_width_px: i32,
    pub center_max_height_ratio: f64,
    pub toast_margin_px: i32,
    pub follow_focused_monitor: bool,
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
            max_history: 100,
            center_width_px: 388,
            toast_width_px: 360,
            center_max_height_ratio: 0.78,
            toast_margin_px: 12,
            follow_focused_monitor: true,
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
        self.max_history = self.max_history.clamp(10, 500);
        self.center_width_px = self.center_width_px.clamp(320, 520);
        self.toast_width_px = self.toast_width_px.clamp(280, 480);
        self.center_max_height_ratio = self.center_max_height_ratio.clamp(0.4, 0.92);
        self.toast_margin_px = self.toast_margin_px.clamp(4, 48);
        self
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
            center_width_px: 100,
            toast_width_px: 999,
            center_max_height_ratio: 2.5,
            ..NotificationsConfig::default()
        }
        .sanitized();
        assert_eq!(cfg.max_visible_toasts, 8);
        assert_eq!(cfg.center_width_px, 320);
        assert_eq!(cfg.toast_width_px, 480);
        assert!((cfg.center_max_height_ratio - 0.92).abs() < 1e-6);
    }

    #[test]
    fn loads_partial_json_config_with_defaults() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.notifications_config(),
            r#"{"toast_corner": "top_right", "max_visible_toasts": 4}"#,
        )
        .unwrap();
        let cfg = NotificationsConfig::load(&paths);
        assert_eq!(cfg.toast_corner, ToastCorner::TopRight);
        assert_eq!(cfg.max_visible_toasts, 4);
        assert_eq!(cfg.timeout_normal_ms, 6000);
        assert!(cfg.auto_dnd_fullscreen);
        assert!(cfg.auto_dnd_screen_share);
    }
}
