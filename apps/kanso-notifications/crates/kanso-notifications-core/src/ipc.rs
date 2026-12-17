use crate::model::{NotificationSummaryDto, StateSnapshot};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DndCommand {
    On,
    Off,
    Toggle,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Toggle {
        #[serde(default)]
        output: Option<String>,
    },
    Show {
        #[serde(default)]
        output: Option<String>,
    },
    Hide,
    Dnd {
        mode: DndCommand,
    },
    Clear {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        permanent: bool,
    },
    DismissToasts {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        id: Option<u32>,
        #[serde(default)]
        on_paste: bool,
    },
    ArchiveList,
    ArchiveClear,
    ArchiveRestore {
        id: u32,
    },
    Undo,
    Inhibit {
        id: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Uninhibit {
        id: String,
        #[serde(default)]
        all: bool,
    },
    ClearInhibitors,
    Reload,
    Status,
    List,
    Watch,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub state: StateSnapshot,
    #[serde(default)]
    pub notifications: Option<Vec<NotificationSummaryDto>>,
    #[serde(default)]
    pub message: Option<String>,
}

pub fn send_request(socket_path: &Path, request: &IpcRequest) -> io::Result<IpcResponse> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;

    let payload = serde_json::to_string(request)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    writeln!(stream, "{payload}")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty response from kanso-notifications daemon",
        ));
    }

    serde_json::from_str(line.trim()).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub fn watch_events<F>(socket_path: &Path, mut on_state: F) -> io::Result<()>
where
    F: FnMut(StateSnapshot) -> bool,
{
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let payload = serde_json::to_string(&IpcRequest::Watch)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    writeln!(stream, "{payload}")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(state) = serde_json::from_str::<StateSnapshot>(trimmed) {
            if !on_state(state) {
                break;
            }
        }
    }
    Ok(())
}

/// Best-effort fire-and-forget hide command to sibling Kanso shell popups (mutual exclusion).
pub fn send_sibling_hide(socket_path: &Path) {
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(150)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(150)));
    let _ = writeln!(stream, r#"{{"cmd":"hide"}}"#);
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use tempfile::TempDir;

    #[test]
    fn roundtrips_ipc_request_and_response() {
        let tmp = TempDir::new().unwrap();
        let sock = tmp.path().join("notifications.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(req, IpcRequest::Toggle { .. }));
            let resp = IpcResponse {
                ok: true,
                state: StateSnapshot {
                    visible: true,
                    unread_count: 0,
                    total_count: 2,
                    archive_count: 1,
                    dnd: false,
                    inhibited: false,
                    effective_dnd: false,
                    fullscreen_active: false,
                    wayfire_state: "ready".to_owned(),
                    focused_output: Some("DP-1".to_owned()),
                    inhibit_reasons: vec![],
                    visible_toast_count: 0,
                    overflow_toast_count: 0,
                },
                notifications: None,
                message: None,
            };
            writeln!(stream, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
        });

        let resp = send_request(&sock, &IpcRequest::Toggle { output: None }).unwrap();
        assert!(resp.ok);
        assert!(resp.state.visible);
        assert_eq!(resp.state.wayfire_state, "ready");
        assert_eq!(resp.state.focused_output.as_deref(), Some("DP-1"));
        assert_eq!(resp.state.total_count, 2);
        assert_eq!(resp.state.archive_count, 1);
        server.join().unwrap();
    }

    #[test]
    fn dismiss_toasts_request_defaults_optional_fields() {
        let legacy: IpcRequest =
            serde_json::from_str(r#"{"cmd":"dismiss_toasts","app":"Kanso Screenshot"}"#).unwrap();
        assert_eq!(
            legacy,
            IpcRequest::DismissToasts {
                app: Some("Kanso Screenshot".to_owned()),
                id: None,
                on_paste: false,
            }
        );

        let on_paste: IpcRequest = serde_json::from_str(
            r#"{"cmd":"dismiss_toasts","app":"Kanso Screenshot","id":42,"on_paste":true}"#,
        )
        .unwrap();
        assert_eq!(
            on_paste,
            IpcRequest::DismissToasts {
                app: Some("Kanso Screenshot".to_owned()),
                id: Some(42),
                on_paste: true,
            }
        );
    }
}
