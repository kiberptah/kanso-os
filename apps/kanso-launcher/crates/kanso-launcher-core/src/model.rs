use crate::category::CategoryId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Extensible item kinds so future providers (calculator, clipboard history,
/// power controls, direct commands) share one unified launcher model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Application,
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
    /// Reserved for future calculator & clipboard history providers.
    CopyText { text: String },
    /// Reserved for future shutdown / restart / suspend / lock controls.
    SessionPower { verb: String },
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
