use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Next {
        #[serde(default)]
        all_workspaces: Option<bool>,
    },
    Prev {
        #[serde(default)]
        all_workspaces: Option<bool>,
    },
    Show {
        #[serde(default)]
        all_workspaces: Option<bool>,
    },
    Hide,
    Reload,
    Status,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub visible: bool,
    #[serde(default)]
    pub window_count: Option<usize>,
    #[serde(default)]
    pub selected_index: Option<usize>,
    #[serde(default)]
    pub layout_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wayfire_state: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

impl IpcResponse {
    pub fn ok(visible: bool) -> Self {
        Self {
            ok: true,
            visible,
            window_count: None,
            selected_index: None,
            layout_mode: None,
            wayfire_state: None,
            message: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            visible: false,
            window_count: None,
            selected_index: None,
            layout_mode: None,
            wayfire_state: None,
            message: Some(msg.into()),
        }
    }
}

pub fn send_request(socket_path: &Path, req: &IpcRequest) -> Result<IpcResponse, String> {
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("failed to connect to {}: {e}", socket_path.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1500)));

    let mut line =
        serde_json::to_string(req).map_err(|e| format!("failed to serialize request: {e}"))?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("failed to send request: {e}"))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader
        .read_line(&mut resp_line)
        .map_err(|e| format!("failed to read daemon response: {e}"))?;
    if resp_line.trim().is_empty() {
        return Err("empty response from kanso-switcher daemon".to_string());
    }
    serde_json::from_str::<IpcResponse>(resp_line.trim())
        .map_err(|e| format!("invalid daemon response JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_ipc_messages() {
        let req = IpcRequest::Next {
            all_workspaces: Some(true),
        };
        let encoded = serde_json::to_string(&req).unwrap();
        let decoded: IpcRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(req, decoded);

        let resp = IpcResponse {
            ok: true,
            visible: true,
            window_count: Some(5),
            selected_index: Some(1),
            layout_mode: Some("vertical".to_string()),
            wayfire_state: Some("ready".to_string()),
            message: None,
        };
        let encoded_resp = serde_json::to_string(&resp).unwrap();
        let decoded_resp: IpcResponse = serde_json::from_str(&encoded_resp).unwrap();
        assert_eq!(resp, decoded_resp);
    }
}
