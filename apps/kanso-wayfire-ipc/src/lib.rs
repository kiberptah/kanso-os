//! Wayfire IPC. Commands and watches use separate connections so a lost
//! response can never cause a mutating command to be silently replayed.
use serde_json::{json, Value};
use socket2::{Domain, SockAddr, Socket, Type};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_FRAME: usize = 1 << 20; // Wayfire plugins/ipc/ipc.cpp MAX_MESSAGE_LEN
const HANDSHAKE: Duration = Duration::from_secs(2);
const MIN_RETRY: Duration = Duration::from_millis(250);
const MAX_RETRY: Duration = Duration::from_secs(2);

fn is_socket(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Explicit inputs let headless callers keep alternate homes isolated.
pub fn resolve(
    explicit: Option<PathBuf>,
    runtime: Option<PathBuf>,
    display: Option<String>,
) -> Option<PathBuf> {
    if let Some(path) = explicit.filter(|p| is_socket(p)) {
        return Some(path);
    }
    let dir = runtime?;
    let prefix = match display.filter(|s| !s.is_empty()) {
        Some(name) => {
            let preferred = dir.join(format!("wayfire-{name}-.socket"));
            if is_socket(&preferred) {
                return Some(preferred);
            }
            format!("wayfire-{name}-")
        }
        None => "wayfire-".to_owned(),
    };
    let mut candidates = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.starts_with(&prefix) && s.ends_with(".socket"))
                && is_socket(p)
        });
    let candidate = candidates.next()?;
    // Never guess between concurrent graphical sessions.
    candidates.next().is_none().then_some(candidate)
}

pub fn discover_socket() -> Option<PathBuf> {
    resolve(
        env::var_os("WAYFIRE_SOCKET").map(PathBuf::from),
        env::var_os("XDG_RUNTIME_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        env::var("WAYLAND_DISPLAY").ok(),
    )
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub fn connect(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    // Set timeouts before connect as the compositor's backlog can fill.
    socket.set_write_timeout(Some(timeout))?;
    socket.set_read_timeout(Some(timeout))?;
    socket.connect(&SockAddr::unix(path)?)?;
    Ok(std::os::fd::OwnedFd::from(socket).into())
}

pub fn write_frame(stream: &mut UnixStream, message: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > MAX_FRAME {
        return Err(invalid("oversized Wayfire request"));
    }
    stream.write_all(&(bytes.len() as u32).to_le_bytes())?;
    stream.write_all(&bytes)
}

pub fn read_frame(stream: &mut UnixStream) -> io::Result<Value> {
    read_frame_limited(stream, MAX_FRAME)
}

pub fn read_frame_limited(stream: &mut UnixStream, limit: usize) -> io::Result<Value> {
    let mut header = [0; 4];
    stream.read_exact(&mut header)?;
    read_body(stream, header, limit)
}

fn read_body(stream: &mut UnixStream, header: [u8; 4], limit: usize) -> io::Result<Value> {
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > limit.min(MAX_FRAME) {
        return Err(invalid(format!("invalid Wayfire frame length {len}")));
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| invalid(e.to_string()))
}

pub fn call(path: &Path, method: &str, data: Value, timeout: Duration) -> io::Result<Value> {
    let mut stream = connect(path, timeout)?;
    request(&mut stream, method, data)
}

/// Discard the connection on any I/O or framing failure.
pub fn request(stream: &mut UnixStream, method: &str, data: Value) -> io::Result<Value> {
    write_frame(stream, &json!({"method": method, "data": data}))?;
    read_frame(stream)
}

fn read_event(stream: &mut UnixStream, timeout: Duration) -> io::Result<Value> {
    // Idle watches have no heartbeat. Bound incomplete frames once the
    // first bytes have arrived, without polling an idle connection.
    stream.set_read_timeout(None)?;
    let mut header = [0; 4];
    let count = loop {
        match stream.read(&mut header) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => break n?,
        }
    };
    stream.set_read_timeout(Some(timeout))?;
    stream.read_exact(&mut header[count..])?;
    let event = read_body(stream, header, MAX_FRAME)?;
    if event.get("event").and_then(Value::as_str).is_none() {
        return Err(invalid("unexpected reply on Wayfire event stream"));
    }
    Ok(event)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Connecting,
    Syncing,
    Ready,
    Disconnected,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Syncing => "syncing",
            Self::Ready => "ready",
            Self::Disconnected => "disconnected",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Update<T> {
    State(State),
    Ready(T),
    Event(Value),
}

/// Snapshot queries share the ordered event connection. A read-only
/// snapshot can run more than once if its constituent replies disagree.
pub struct Snapshot<'a> {
    stream: &'a mut UnixStream,
    path: &'a Path,
    deadline: Instant,
    has_reply: bool,
    dirty: bool,
}

impl Snapshot<'_> {
    pub fn path(&self) -> &Path {
        self.path
    }

    pub fn query(&mut self, method: &str, data: Value) -> io::Result<Value> {
        write_frame(self.stream, &json!({"method": method, "data": data}))?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
            let reply = read_frame(self.stream)?;
            if let Some(error) = reply.get("error") {
                return Err(invalid(format!("{method}: {error}")));
            }
            if reply.get("event").is_none() {
                self.has_reply = true;
                return Ok(reply);
            }
            // Events before the first reply are covered by the snapshot.
            // Later ones may supersede an earlier part of that snapshot.
            self.dirty |= self.has_reply;
        }
    }
}

#[derive(Default)]
struct Control {
    stopped: bool,
    stream: Option<UnixStream>,
}

pub struct Subscription {
    control: Arc<Mutex<Control>>,
    worker: thread::Thread,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut control = self.control.lock().unwrap();
        control.stopped = true;
        if let Some(stream) = control.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.worker.unpark();
    }
}

pub struct Watch<T> {
    // Drop in this order so a blocked sender sees cancellation before the
    // receiver closes and wakes it with a delivery error.
    _subscription: Subscription,
    updates: async_channel::Receiver<Update<T>>,
}

impl<T> Watch<T> {
    pub async fn recv(&self) -> Option<Update<T>> {
        self.updates.recv().await.ok()
    }
}

/// Receive ordered, bounded updates from an async main loop.
pub fn watch<T: Send + 'static>(
    events: &'static [&'static str],
    snapshot: impl Fn(&mut Snapshot<'_>) -> io::Result<T> + Send + 'static,
) -> Watch<T> {
    let (sender, updates) = async_channel::bounded(64);
    let subscription = subscribe(events, snapshot, move |update| {
        sender
            .send_blocking(update)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    });
    Watch {
        _subscription: subscription,
        updates,
    }
}

/// Invoke callbacks on a dedicated worker for the lifetime of the handle.
pub fn subscribe<T>(
    events: &'static [&'static str],
    snapshot: impl Fn(&mut Snapshot<'_>) -> io::Result<T> + Send + 'static,
    mut deliver: impl FnMut(Update<T>) -> io::Result<()> + Send + 'static,
) -> Subscription {
    let control = Arc::new(Mutex::new(Control::default()));
    let shared = control.clone();
    let worker = thread::spawn(move || {
        let _ = drive(events, snapshot, &mut deliver, &shared, discover_socket);
    });
    Subscription {
        control,
        worker: worker.thread().clone(),
    }
}

/// Run on the current thread. An application error invalidates the snapshot
/// and triggers recovery as does a transport failure.
pub fn run<T>(
    events: &[&str],
    snapshot: impl Fn(&mut Snapshot<'_>) -> io::Result<T>,
    mut deliver: impl FnMut(Update<T>) -> io::Result<()>,
) -> io::Result<()> {
    drive(
        events,
        snapshot,
        &mut deliver,
        &Mutex::new(Control::default()),
        discover_socket,
    )
}

#[derive(Default)]
struct Recovery {
    ready_since: Option<Instant>,
    delay: Duration,
    last_error: Option<String>,
}

impl Recovery {
    fn ready(&mut self, now: Instant) {
        self.ready_since = Some(now);
        self.last_error = None;
    }

    fn retry_delay(&mut self, now: Instant) -> Duration {
        // A slow handshake or a stream that immediately closes after
        // synchronization must not reset the backoff.
        self.delay = match self.ready_since.take() {
            Some(start) if now.duration_since(start) >= MAX_RETRY => MIN_RETRY,
            _ => (self.delay * 2).clamp(MIN_RETRY, MAX_RETRY),
        };
        self.delay
    }
}

fn drive<T>(
    events: &[&str],
    snapshot: impl Fn(&mut Snapshot<'_>) -> io::Result<T>,
    deliver: &mut impl FnMut(Update<T>) -> io::Result<()>,
    control: &Mutex<Control>,
    discover: impl Fn() -> Option<PathBuf>,
) -> io::Result<()> {
    let mut recovery = Recovery::default();
    while !control.lock().unwrap().stopped {
        deliver(Update::State(State::Connecting))?;
        let result = (|| {
            let path = discover()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no Wayfire socket"))?;
            let mut stream = connect(&path, HANDSHAKE)?;
            {
                let mut guard = control.lock().unwrap();
                if guard.stopped {
                    return Ok(());
                }
                guard.stream = Some(stream.try_clone()?);
            }
            session(
                &mut stream,
                &path,
                events,
                &snapshot,
                deliver,
                &mut recovery,
            )
        })();
        {
            let mut guard = control.lock().unwrap();
            guard.stream = None;
            if guard.stopped {
                break;
            }
        }
        let delay = recovery.retry_delay(Instant::now());
        if let Err(error) = result {
            let reason = error.to_string();
            if recovery.last_error.as_ref() != Some(&reason) {
                eprintln!("Wayfire subscription lost ({reason}), retrying");
                recovery.last_error = Some(reason);
            }
        }
        deliver(Update::State(State::Disconnected))?;
        thread::park_timeout(delay);
    }
    Ok(())
}

fn session<T>(
    stream: &mut UnixStream,
    path: &Path,
    events: &[&str],
    snapshot: &impl Fn(&mut Snapshot<'_>) -> io::Result<T>,
    deliver: &mut impl FnMut(Update<T>) -> io::Result<()>,
    recovery: &mut Recovery,
) -> io::Result<()> {
    write_frame(
        stream,
        &json!({"method": "window-rules/events/watch", "data": {"events": events}}),
    )?;
    let ack = read_frame(stream)?;
    if ack.get("result").and_then(Value::as_str) != Some("ok") || ack.get("error").is_some() {
        return Err(invalid(format!("Wayfire watch rejected: {ack}")));
    }
    deliver(Update::State(State::Syncing))?;
    let deadline = Instant::now() + HANDSHAKE;
    let value = loop {
        let mut ctx = Snapshot {
            stream,
            path,
            deadline,
            has_reply: false,
            dirty: false,
        };
        let value = snapshot(&mut ctx)?;
        if !ctx.dirty {
            break value;
        }
    };
    deliver(Update::Ready(value))?;
    recovery.ready(Instant::now());
    loop {
        deliver(Update::Event(read_event(stream, HANDSHAKE)?))?;
    }
}

#[cfg(test)]
mod tests;
