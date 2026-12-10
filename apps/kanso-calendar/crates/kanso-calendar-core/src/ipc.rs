use crate::model::RailPanel;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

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
        #[serde(default)]
        panel: Option<RailPanel>,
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
    pub active_panel: Option<RailPanel>,
    #[serde(default)]
    pub timer_running: bool,
    #[serde(default)]
    pub timer_remaining_secs: u32,
    #[serde(default)]
    pub active_plans: usize,
    #[serde(default)]
    pub zone_count: usize,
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
            "empty response from kanso-calendar daemon",
        ));
    }

    serde_json::from_str(line.trim()).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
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
        let sock = tmp.path().join("calendar.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: IpcRequest = serde_json::from_str(line.trim()).unwrap();
            assert!(matches!(
                req,
                IpcRequest::Show {
                    panel: Some(RailPanel::Timer),
                    ..
                }
            ));
            let resp = IpcResponse {
                ok: true,
                visible: true,
                active_panel: Some(RailPanel::Timer),
                timer_running: true,
                timer_remaining_secs: 1495,
                active_plans: 2,
                zone_count: 3,
                message: None,
            };
            writeln!(stream, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
        });

        let resp = send_request(
            &sock,
            &IpcRequest::Show {
                output: None,
                panel: Some(RailPanel::Timer),
            },
        )
        .unwrap();
        assert!(resp.ok);
        assert!(resp.visible);
        assert_eq!(resp.active_panel, Some(RailPanel::Timer));
        assert!(resp.timer_running);
        server.join().unwrap();
    }
}
