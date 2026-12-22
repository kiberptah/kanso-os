use crate::category::CategoryId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Extensible item kinds so future providers (calculator, clipboard history,
/// power controls, direct commands) share one unified launcher model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Application,
    Setting,
    File,
    Place,
    SystemAction,
    Web,
    Window,
    Color,
    Time,
    Translation,
    CalculatorResult,
    ClipboardEntry,
    PowerAction,
    Command,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LaunchAction {
    ExecCommand {
        argv: Vec<String>,
        working_dir: Option<String>,
        #[serde(default)]
        display: crate::display::DisplayMode,
    },
    OpenPath {
        path: PathBuf,
    },
    OpenUrl {
        url: String,
    },
    CopyAndOpen {
        text: String,
        url: String,
    },
    FocusWindow {
        id: i64,
    },
    CopyText {
        text: String,
    },
    SessionPower {
        verb: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherItem {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub categories: Vec<CategoryId>,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub desktop_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appimage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak_id: Option<String>,
    #[serde(default)]
    pub added_epoch_secs: u64,
    #[serde(default)]
    pub modified_epoch_secs: u64,
    pub action: LaunchAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherSection {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_name: Option<String>,
    pub items: Vec<LauncherItem>,
}

impl LauncherItem {
    pub const TOGGLE_THEME_ID: &'static str = "action:theme";

    pub fn keeps_launcher_open(&self) -> bool {
        matches!(self.action, LaunchAction::CopyText { .. })
            || (self.kind == ItemKind::SystemAction && self.id == Self::TOGGLE_THEME_ID)
    }

    pub fn result(
        id: impl Into<String>,
        kind: ItemKind,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        icon: &str,
        action: LaunchAction,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            subtitle: Some(subtitle.into()),
            icon: Some(icon.to_owned()),
            categories: vec![],
            keywords: vec![],
            desktop_path: None,
            appimage_id: None,
            flatpak_id: None,
            added_epoch_secs: 0,
            modified_epoch_secs: 0,
            action,
        }
    }
}
