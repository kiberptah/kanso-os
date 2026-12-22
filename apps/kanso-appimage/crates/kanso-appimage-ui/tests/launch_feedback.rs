use std::os::unix::net::UnixDatagram;
use std::process::Command;

#[test]
fn appimage_launch_does_not_request_a_pointer_ring() {
    let dir = tempfile::tempdir().unwrap();
    let socket = UnixDatagram::bind(dir.path().join("kanso-launch-test")).unwrap();
    socket.set_nonblocking(true).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_kanso-appimage"))
        .args(["run", "/usr/bin/true"])
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("WAYLAND_DISPLAY", "test")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        socket.recv(&mut [0; 8]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
