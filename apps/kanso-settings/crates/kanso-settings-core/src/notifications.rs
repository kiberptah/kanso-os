use crate::fs_util::write_or_plan;
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs;
use std::io;
use std::process::{Command, Stdio};

pub const MIN_VISIBLE_TOASTS: usize = 1;
pub const MAX_VISIBLE_TOASTS: usize = 8;
pub const MIN_TOAST_TIMEOUT_SECONDS: u32 = 2;
pub const MAX_TOAST_TIMEOUT_SECONDS: u32 = 30;
pub const MAX_TOAST_TIMEOUT_MS: u32 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationToastCorner {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
}

impl NotificationToastCorner {
    pub const ALL: &'static [Self] = &[
        Self::BottomRight,
        Self::TopRight,
        Self::BottomLeft,
        Self::TopLeft,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BottomRight => "bottom_right",
            Self::TopRight => "top_right",
            Self::BottomLeft => "bottom_left",
            Self::TopLeft => "top_left",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::BottomRight => "Bottom right",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::TopLeft => "Top left",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "bottom_right" => Some(Self::BottomRight),
            "top_right" => Some(Self::TopRight),
            "bottom_left" => Some(Self::BottomLeft),
            "top_left" => Some(Self::TopLeft),
            _ => None,
        }
    }
}

/// User-configurable subset of `~/.config/kanso/notifications.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsSettings {
    pub toast_corner: NotificationToastCorner,
    pub max_visible_toasts: usize,
    pub timeout_normal_ms: u32,
    pub follow_focused_monitor: bool,
    /// Automatically hide the floating Kanso Screenshot toast banner once
    /// the screenshot is pasted (leaving it available in Notification Center).
    pub dismiss_screenshot_toast_on_paste: bool,
    pub auto_dnd_fullscreen: bool,
    pub auto_dnd_screen_share: bool,
    pub critical_bypasses_dnd: bool,
    pub persist_history: bool,
    pub archive_enabled: bool,
}

impl Default for NotificationsSettings {
    fn default() -> Self {
        Self {
            toast_corner: NotificationToastCorner::BottomRight,
            max_visible_toasts: 3,
            timeout_normal_ms: 6000,
            follow_focused_monitor: true,
            dismiss_screenshot_toast_on_paste: true,
            auto_dnd_fullscreen: true,
            auto_dnd_screen_share: true,
            critical_bypasses_dnd: true,
            persist_history: true,
            archive_enabled: true,
        }
    }
}

impl NotificationsSettings {
    pub fn sanitized(mut self) -> Self {
        self.max_visible_toasts = self
            .max_visible_toasts
            .clamp(MIN_VISIBLE_TOASTS, MAX_VISIBLE_TOASTS);
        self.timeout_normal_ms = self.timeout_normal_ms.min(MAX_TOAST_TIMEOUT_MS);
        self
    }

    pub fn timeout_seconds_clamped(&self) -> u32 {
        let secs = ((self.timeout_normal_ms + 500) / 1000).max(MIN_TOAST_TIMEOUT_SECONDS);
        secs.min(MAX_TOAST_TIMEOUT_SECONDS)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationsApplyReport {
    pub actions: Vec<String>,
    pub reloaded_daemon: bool,
}

pub fn load_notifications_settings(paths: &KansoPaths) -> NotificationsSettings {
    let path = paths.notifications_json();
    let Ok(raw) = fs::read_to_string(&path) else {
        return NotificationsSettings::default();
    };
    serde_json::from_str::<NotificationsSettings>(&raw)
        .map(NotificationsSettings::sanitized)
        .unwrap_or_default()
}

/// Serializes `cfg` merged into any existing JSON object in `existing_raw` so
/// advanced or unrecognized keys in `~/.config/kanso/notifications.json` remain intact.
pub fn render_notifications_json(
    existing_raw: Option<&str>,
    cfg: &NotificationsSettings,
) -> String {
    let cfg = cfg.clone().sanitized();
    let mut map = existing_raw
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();

    map.entry("schema_version".to_string())
        .or_insert_with(|| Value::from(1u32));
    map.insert(
        "toast_corner".to_string(),
        Value::from(cfg.toast_corner.as_str()),
    );
    map.insert(
        "max_visible_toasts".to_string(),
        Value::from(cfg.max_visible_toasts as u64),
    );
    map.insert(
        "timeout_normal_ms".to_string(),
        Value::from(cfg.timeout_normal_ms),
    );
    map.insert(
        "follow_focused_monitor".to_string(),
        Value::from(cfg.follow_focused_monitor),
    );
    map.insert(
        "dismiss_screenshot_toast_on_paste".to_string(),
        Value::from(cfg.dismiss_screenshot_toast_on_paste),
    );
    map.insert(
        "auto_dnd_fullscreen".to_string(),
        Value::from(cfg.auto_dnd_fullscreen),
    );
    map.insert(
        "auto_dnd_screen_share".to_string(),
        Value::from(cfg.auto_dnd_screen_share),
    );
    map.insert(
        "critical_bypasses_dnd".to_string(),
        Value::from(cfg.critical_bypasses_dnd),
    );
    map.insert(
        "persist_history".to_string(),
        Value::from(cfg.persist_history),
    );
    map.insert(
        "archive_enabled".to_string(),
        Value::from(cfg.archive_enabled),
    );

    let mut rendered =
        serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| "{}".to_string());
    rendered.push('\n');
    rendered
}

pub fn apply_notifications_settings(
    paths: &KansoPaths,
    cfg: &NotificationsSettings,
    dry_run: bool,
) -> io::Result<NotificationsApplyReport> {
    let target = paths.notifications_json();
    let existing = fs::read_to_string(&target).ok();
    let rendered = render_notifications_json(existing.as_deref(), cfg);

    let mut actions = Vec::new();
    actions.push(write_or_plan(&target, &rendered, dry_run)?);

    let mut reloaded_daemon = false;
    if dry_run {
        actions.push("[DRY-RUN] exec kanso-notifications reload".to_string());
    } else if paths.is_live_home() {
        let bin = env::var("KANSO_NOTIFICATIONS_BIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "kanso-notifications".to_string());
        match Command::new(&bin)
            .arg("reload")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(status) if status.success() => {
                reloaded_daemon = true;
                actions.push("[RELOADED] kanso-notifications".to_string());
            }
            _ => {
                actions.push("[SKIPPED] kanso-notifications reload (daemon inactive)".to_string());
            }
        }
    }

    Ok(NotificationsApplyReport {
        actions,
        reloaded_daemon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_enable_dismiss_screenshot_toast_on_paste() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        let cfg = load_notifications_settings(&paths);
        assert_eq!(cfg.toast_corner, NotificationToastCorner::BottomRight);
        assert_eq!(cfg.max_visible_toasts, 3);
        assert_eq!(cfg.timeout_normal_ms, 6000);
        assert!(cfg.follow_focused_monitor);
        assert!(cfg.dismiss_screenshot_toast_on_paste);
        assert!(cfg.auto_dnd_fullscreen);
        assert!(cfg.auto_dnd_screen_share);
        assert!(cfg.critical_bypasses_dnd);
        assert!(cfg.persist_history);
        assert!(cfg.archive_enabled);
    }

    #[test]
    fn apply_preserves_unknown_json_fields_and_roundtrips() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.notifications_json(),
            r#"{
  "schema_version": 1,
  "center_width_px": 412,
  "hover_resume_grace_ms": 2500,
  "toast_corner": "top_left"
}
"#,
        )
        .unwrap();

        let mut cfg = load_notifications_settings(&paths);
        assert_eq!(cfg.toast_corner, NotificationToastCorner::TopLeft);
        assert!(cfg.dismiss_screenshot_toast_on_paste);

        cfg.dismiss_screenshot_toast_on_paste = false;
        cfg.max_visible_toasts = 5;
        cfg.timeout_normal_ms = 9000;

        let dry = apply_notifications_settings(&paths, &cfg, true).unwrap();
        assert!(dry.actions.iter().any(|a| a.starts_with("[DRY-RUN] write")));
        // Dry-run must not mutate disk
        assert!(load_notifications_settings(&paths).dismiss_screenshot_toast_on_paste);

        let applied = apply_notifications_settings(&paths, &cfg, false).unwrap();
        assert!(applied.actions.iter().any(|a| a.starts_with("[UPDATED]")));

        let reloaded = load_notifications_settings(&paths);
        assert_eq!(reloaded, cfg);

        let raw: Value =
            serde_json::from_str(&fs::read_to_string(paths.notifications_json()).unwrap()).unwrap();
        assert_eq!(raw["center_width_px"], 412);
        assert_eq!(raw["hover_resume_grace_ms"], 2500);
        assert_eq!(raw["dismiss_screenshot_toast_on_paste"], false);
        assert_eq!(raw["toast_corner"], "top_left");
    }

    #[test]
    fn corner_parser_accepts_snake_and_kebab_case() {
        assert_eq!(
            NotificationToastCorner::from_key("top-right"),
            Some(NotificationToastCorner::TopRight)
        );
        assert_eq!(
            NotificationToastCorner::from_key("bottom_left"),
            Some(NotificationToastCorner::BottomLeft)
        );
        assert_eq!(NotificationToastCorner::from_key("center"), None);
    }
}
