//! Best-effort startup indication. The parent still owns child supervision.
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

pub fn started(pid: u32) {
    if let (Some(runtime), Ok(display)) = (
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var("WAYLAND_DISPLAY"),
    ) {
        if !display.contains('/') && !display.is_empty() {
            let path = PathBuf::from(runtime).join(format!("kanso-launch-{display}"));
            let _ = send(&path, pid);
        }
    }
}

fn send(path: &Path, pid: u32) -> std::io::Result<usize> {
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(&pid.to_ne_bytes(), path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_only_pid_and_tolerates_missing_listener() {
        let dir = std::env::temp_dir().join(format!("launch-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("socket");
        assert!(send(&path, 42).is_err());
        let socket = UnixDatagram::bind(&path).unwrap();
        socket.set_nonblocking(true).unwrap();
        assert_eq!(send(&path, 42).unwrap(), 4);
        let mut buf = [0; 4];
        assert_eq!(socket.recv(&mut buf).unwrap(), 4);
        assert_eq!(u32::from_ne_bytes(buf), 42);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
