//! Own the pathname independently of a listener moved into a thread or GLib source.

use socket2::{Domain, SockAddr, Socket, Type};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

#[must_use = "hold this guard until the daemon exits"]
#[derive(Debug)]
pub struct SocketGuard {
    path: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

fn identity(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "not a Unix socket",
        ));
    }
    Ok((meta.dev(), meta.ino()))
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if identity(&self.path).ok() == Some(self.identity) {
            let _ = fs::remove_file(&self.path);
        }
        // Never unlink the lock file. Competing owners must lock the same inode.
    }
}

pub fn bind(path: &Path) -> io::Result<(SocketGuard, UnixListener)> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("sock.lock"))?;
    lock.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => io::Error::from(ErrorKind::AddrInUse),
        fs::TryLockError::Error(e) => e,
    })?;

    let listener = match UnixListener::bind(path) {
        Ok(listener) => listener,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            // A previous release may own a listener without holding the lock.
            // A full backlog, timeout, or protocol mismatch never proves it dead.
            let old = identity(path)?;
            let probe = Socket::new(Domain::UNIX, Type::STREAM, None)?;
            probe.set_nonblocking(true)?;
            match probe.connect(&SockAddr::unix(path)?) {
                Err(err)
                    if err.kind() == ErrorKind::ConnectionRefused && identity(path)? == old =>
                {
                    fs::remove_file(path)?;
                    UnixListener::bind(path)?
                }
                _ => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    let guard = SocketGuard {
        path: path.to_owned(),
        identity: identity(path)?,
        _lock: lock,
    };
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok((guard, listener))
}

pub fn bind_nonblocking(path: &Path) -> io::Result<(SocketGuard, UnixListener)> {
    let (guard, listener) = bind(path)?;
    listener.set_nonblocking(true)?;
    Ok((guard, listener))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixStream;

    fn with_socket(test: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!(
            "kanso-ipc-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir).unwrap();
        test(&dir.join("test.sock"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exclusive_even_if_path_disappears() {
        with_socket(|path| {
            let (_guard, _listener) = bind(path).unwrap();
            assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o600);
            assert_eq!(bind(path).unwrap_err().kind(), ErrorKind::AddrInUse);
            UnixStream::connect(path).unwrap();
            fs::remove_file(path).unwrap();
            assert_eq!(bind(path).unwrap_err().kind(), ErrorKind::AddrInUse);
        });
    }

    #[test]
    fn respect_legacy_listener_and_reclaim_refused_socket() {
        with_socket(|path| {
            let old = UnixListener::bind(path).unwrap();
            assert_eq!(bind(path).unwrap_err().kind(), ErrorKind::AddrInUse);
            UnixStream::connect(path).unwrap();
            drop(old);
            let (guard, listener) = bind_nonblocking(path).unwrap();
            assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
            drop(guard);
            assert!(!path.exists());
        });
    }

    #[test]
    fn never_remove_a_replacement_or_other_files() {
        with_socket(|path| {
            let (guard, _listener) = bind(path).unwrap();
            fs::remove_file(path).unwrap();
            let _new = UnixListener::bind(path).unwrap();
            drop(guard);
            UnixStream::connect(path).unwrap();
            fs::remove_file(path).unwrap();
            fs::write(path, "keep").unwrap();
            assert!(bind(path).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), "keep");
            fs::remove_file(path).unwrap();
            symlink("missing", path).unwrap();
            assert!(bind(path).is_err());
            assert!(path.is_symlink());
        });
    }
}
