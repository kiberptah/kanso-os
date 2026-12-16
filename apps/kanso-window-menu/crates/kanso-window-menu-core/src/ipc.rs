use crate::model::WindowMenuTarget;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum DaemonRequest {
    Hide,
    Reload,
    Status,
    Quit,
    Show { target: WindowMenuTarget },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub visible: bool,
    #[serde(default)]
    pub wayfire_state: String,
    pub wayfire_connected: bool,
    pub wayfire_event_supported: bool,
    pub target_view_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<DaemonStatus>,
}

impl DaemonResponse {
    pub fn ok(message: Option<String>) -> Self {
        Self {
            ok: true,
            message,
            status: None,
        }
    }

    pub fn with_status(status: DaemonStatus) -> Self {
        Self {
            ok: true,
            message: None,
            status: Some(status),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: Some(message.into()),
            status: None,
        }
    }
}

pub fn send_daemon_request(
    sock_path: &Path,
    req: &DaemonRequest,
) -> Result<DaemonResponse, String> {
    let mut stream = UnixStream::connect(sock_path)
        .map_err(|e| format!("connect daemon socket {}: {e}", sock_path.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let mut line = serde_json::to_string(req).map_err(|e| format!("serialize request: {e}"))?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("write request: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader
        .read_line(&mut resp_line)
        .map_err(|e| format!("read response: {e}"))?;
    serde_json::from_str(&resp_line).map_err(|e| format!("parse response: {e}"))
}
