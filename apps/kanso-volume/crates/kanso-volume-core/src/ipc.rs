use crate::model::{AudioSnapshot, DefaultMicState, OutputDevice};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicMuteAction {
    On,
    Off,
    Toggle,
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
        /// Prefer the matching application's slider when unambiguous
        #[serde(default)]
        player: Option<String>,
        /// Media title to distinguish multiple streams of one application
        #[serde(default)]
        track: Option<String>,
    },
    Hide,
    Reload,
    Status,
    List,
    SetOutput {
        target: String,
    },
    MicMute {
        action: MicMuteAction,
    },
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub visible: bool,
    #[serde(default)]
    pub master_volume: Option<u32>,
    #[serde(default)]
    pub master_muted: Option<bool>,
    #[serde(default)]
    pub app_count: Option<usize>,
    #[serde(default)]
    pub outputs: Option<Vec<OutputDevice>>,
    #[serde(default)]
    pub default_mic: Option<DefaultMicState>,
    #[serde(default)]
    pub snapshot: Option<AudioSnapshot>,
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
            "empty response from kanso-volume daemon",
        ));
    }

    serde_json::from_str(line.trim()).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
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
        let sock = tmp.path().join("volume.sock");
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
                visible: true,
                master_volume: Some(45),
                master_muted: Some(false),
                app_count: Some(2),
                outputs: Some(vec![OutputDevice {
                    index: 1,
                    name: "alsa_output.studio".into(),
                    description: "Studio Monitors".into(),
                    icon_name: "audio-speakers-symbolic".into(),
                    is_default: true,
                    channels: 2,
                    kanso_managed: true,
                    kanso_parent_node: "alsa_output.raw".into(),
                    kanso_parent_channels: "1-2".into(),
                }]),
                default_mic: Some(DefaultMicState {
                    index: Some(7),
                    name: "alsa_input.mic".into(),
                    description: "USB Mic".into(),
                    muted: true,
                    available: true,
                }),
                snapshot: None,
                message: None,
            };
            writeln!(stream, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
        });

        let resp = send_request(&sock, &IpcRequest::Toggle { output: None }).unwrap();
        assert!(resp.ok);
        assert!(resp.visible);
        assert_eq!(resp.master_volume, Some(45));
        assert_eq!(resp.app_count, Some(2));
        assert_eq!(resp.outputs.as_ref().map(Vec::len), Some(1));
        assert_eq!(resp.default_mic.as_ref().map(|m| m.muted), Some(true));
        server.join().unwrap();
    }

    #[test]
    fn serializes_set_output_and_mic_mute_requests() {
        let set_out = IpcRequest::SetOutput {
            target: "alsa_output.headphones".to_string(),
        };
        let raw_out = serde_json::to_string(&set_out).unwrap();
        assert!(raw_out.contains(r#""cmd":"set_output""#));
        assert_eq!(
            serde_json::from_str::<IpcRequest>(&raw_out).unwrap(),
            set_out
        );

        for action in [MicMuteAction::On, MicMuteAction::Off, MicMuteAction::Toggle] {
            let req = IpcRequest::MicMute { action };
            let raw = serde_json::to_string(&req).unwrap();
            assert!(raw.contains(r#""cmd":"mic_mute""#));
            assert_eq!(serde_json::from_str::<IpcRequest>(&raw).unwrap(), req);
        }
    }
}
