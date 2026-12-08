use crate::model::RouterStatus;
use serde::{Deserialize, Serialize};
use std::env;
use std::path::PathBuf;

pub const IPC_SOCKET_NAME: &str = "kanso-audio-router.sock";

/// Resolves `$XDG_RUNTIME_DIR/kanso-audio-router.sock`.
pub fn socket_path() -> PathBuf {
    let runtime_dir = env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    PathBuf::from(runtime_dir).join(IPC_SOCKET_NAME)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    Reload,
    ApplyPolicy,
    Quit,
    Ping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<RouterStatus>,
}

impl IpcResponse {
    pub fn ok_message(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(message.into()),
            error: None,
            status: None,
        }
    }

    pub fn ok_status(status: RouterStatus) -> Self {
        Self {
            ok: true,
            message: None,
            error: None,
            status: Some(status),
        }
    }

    pub fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: None,
            error: Some(error.into()),
            status: None,
        }
    }
}
