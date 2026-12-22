use std::os::unix::net::UnixDatagram;
use std::process::Command;

#[test]
fn only_launches_outside_thunar_request_a_ring() {
    let dir = tempfile::tempdir().unwrap();
    let socket = UnixDatagram::bind(dir.path().join("kanso-launch-test")).unwrap();
    socket.set_nonblocking(true).unwrap();
    for from_thunar in [true, false] {
        let mut run = Command::new(env!("CARGO_BIN_EXE_kanso-appimage"));
        run.args(["run", "/usr/bin/true"])
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("WAYLAND_DISPLAY", "test")
            .env_remove("KANSO_APPIMAGE_FROM_THUNAR");
        if from_thunar {
            run.env("KANSO_APPIMAGE_FROM_THUNAR", "1");
        }
        assert!(run.status().unwrap().success());
        let received = socket.recv(&mut [0; 8]);
        if from_thunar {
            assert_eq!(received.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        } else {
            assert_eq!(received.unwrap(), 4);
        }
    }
}
