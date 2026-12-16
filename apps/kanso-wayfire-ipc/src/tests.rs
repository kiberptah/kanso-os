use super::*;
use std::os::unix::net::UnixListener;
use std::sync::mpsc;

#[test]
fn discovery_prefers_explicit_then_display_and_rejects_ambiguous_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Some(dir.path().to_owned());
    let a = dir.path().join("wayfire-wayland-1-.socket");
    let b = dir.path().join("wayfire-wayland-2-.socket");
    let _a = UnixListener::bind(&a).unwrap();
    let _b = UnixListener::bind(&b).unwrap();
    let display = Some("wayland-2".to_string());
    assert_eq!(
        resolve(Some(a.clone()), runtime.clone(), display.clone()),
        Some(a)
    );
    assert_eq!(resolve(None, runtime.clone(), display), Some(b));
    assert_eq!(resolve(None, runtime.clone(), None), None);
    assert_eq!(resolve(None, runtime, Some("wayland-3".into())), None);
}

#[test]
fn fragmented_and_coalesced_frames_keep_message_boundaries() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    server.write_all(&[2, 0]).unwrap();
    let writer = thread::spawn(move || {
        server.write_all(b"\0\0{}\x02\0\0\0[]").unwrap();
    });
    assert_eq!(read_frame(&mut client).unwrap(), json!({}));
    assert_eq!(read_frame(&mut client).unwrap(), json!([]));
    writer.join().unwrap();
    assert_eq!(
        read_frame(&mut client).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn invalid_lengths_bad_json_and_stalled_frames_are_errors() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    for size in [0, MAX_FRAME as u32 + 1] {
        server.write_all(&size.to_le_bytes()).unwrap();
        assert_eq!(
            read_frame(&mut client).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    server.write_all(b"\x01\0\0\0!").unwrap();
    assert_eq!(
        read_frame(&mut client).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    server.write_all(&[9]).unwrap();
    let error = read_event(&mut client, Duration::from_millis(40)).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
}

fn expect_request(stream: &mut UnixStream, method: &str) {
    stream.set_read_timeout(Some(HANDSHAKE)).unwrap();
    let request = read_frame(stream).unwrap();
    assert_eq!(request["method"], method);
    if method == "window-rules/events/watch" {
        assert_eq!(request["data"]["events"], json!(["changed"]));
    }
}

#[test]
fn only_sustained_readiness_resets_backoff() {
    let mut recovery = Recovery::default();
    let start = Instant::now();
    // Two full setup timeouts, then an accepted watch that drops quickly.
    assert_eq!(recovery.retry_delay(start + HANDSHAKE), MIN_RETRY);
    assert_eq!(recovery.retry_delay(start + HANDSHAKE * 2), MIN_RETRY * 2);
    let ready = start + HANDSHAKE * 3;
    recovery.ready(ready);
    assert_eq!(recovery.retry_delay(ready + MIN_RETRY), MIN_RETRY * 4);
    assert_eq!(recovery.retry_delay(ready + HANDSHAKE), MAX_RETRY);
    assert_eq!(recovery.retry_delay(ready + HANDSHAKE * 2), MAX_RETRY);
    let stable = ready + HANDSHAKE * 3;
    recovery.ready(stable);
    assert_eq!(recovery.retry_delay(stable + MAX_RETRY), MIN_RETRY);
    assert_eq!(recovery.retry_delay(stable + MAX_RETRY * 2), MIN_RETRY * 2);
}

#[test]
fn rejected_snapshot_delivery_does_not_end_an_outage() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    write_frame(&mut server, &json!({"result":"ok"})).unwrap();
    let mut recovery = Recovery {
        last_error: Some("offline".into()),
        ..Recovery::default()
    };
    let result = session(
        &mut client,
        Path::new("mock"),
        &["changed"],
        &|_| Ok(()),
        &mut |update| match update {
            Update::Ready(()) => Err(io::Error::other("offline")),
            _ => Ok(()),
        },
        &mut recovery,
    );
    assert_eq!(result.unwrap_err().to_string(), "offline");
    assert_eq!(recovery.last_error.as_deref(), Some("offline"));
    assert!(recovery.ready_since.is_none());
}

#[test]
fn watch_stops_subscription_before_dropping_queued_updates() {
    struct Queued(Arc<Mutex<Control>>, mpsc::Sender<bool>);
    impl Drop for Queued {
        fn drop(&mut self) {
            self.1.send(self.0.lock().unwrap().stopped).unwrap();
        }
    }

    let control = Arc::new(Mutex::new(Control::default()));
    let (sender, updates) = async_channel::bounded(1);
    let (tx, rx) = mpsc::channel();
    sender
        .try_send(Update::Ready(Queued(control.clone(), tx)))
        .unwrap();
    drop(sender);
    drop(Watch {
        _subscription: Subscription {
            control,
            worker: thread::current(),
        },
        updates,
    });
    assert!(rx.try_recv().unwrap());
}

#[test]
fn inconsistent_snapshot_is_retried_before_exposing_state() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    let writer = thread::spawn(move || {
        expect_request(&mut server, "window-rules/events/watch");
        write_frame(&mut server, &json!({"result":"ok"})).unwrap();
        for index in 1..=2 {
            expect_request(&mut server, "views");
            // This event predates the complete snapshot.
            write_frame(&mut server, &json!({"event":"changed"})).unwrap();
            write_frame(&mut server, &json!([index])).unwrap();
            expect_request(&mut server, "focus");
            if index == 1 {
                write_frame(&mut server, &json!({"event":"changed"})).unwrap();
            }
            write_frame(&mut server, &json!({"id":2})).unwrap();
        }
        write_frame(&mut server, &json!({"event":"changed","id":3})).unwrap();
    });
    let mut updates = Vec::new();
    let mut recovery = Recovery {
        last_error: Some("unexpected end of file".into()),
        ..Recovery::default()
    };
    let result = session(
        &mut client,
        Path::new("mock"),
        &["changed"],
        &|s| Ok((s.query("views", json!({}))?, s.query("focus", json!({}))?)),
        &mut |u| {
            updates.push(u);
            Ok(())
        },
        &mut recovery,
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    assert!(recovery.ready_since.is_some());
    assert!(recovery.last_error.is_none(), "a new outage must be logged");
    writer.join().unwrap();
    assert_eq!(
        updates,
        vec![
            Update::State(State::Syncing),
            Update::Ready((json!([2]), json!({"id":2}))),
            Update::Event(json!({"event":"changed","id":3}))
        ]
    );
}

#[test]
fn startup_rejection_mid_snapshot_drop_and_idle_reconnect_recover() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.socket");
    let target = path.clone();
    let control = Arc::new(Mutex::new(Control::default()));
    let shared = control.clone();
    let (tx, rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        drive(
            &["changed"],
            |s| s.query("views", json!({})),
            &mut |u| {
                tx.send(u).unwrap();
                Ok(())
            },
            &shared,
            || is_socket(&target).then(|| target.clone()),
        )
    });
    let subscription = Subscription {
        control,
        worker: worker.thread().clone(),
    };
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), Update::State(State::Connecting));
    assert_eq!(next(), Update::State(State::Disconnected));
    let listener = UnixListener::bind(path).unwrap();
    // Wake retry sleeps directly so the test doesn't depend on a timer.
    let accept = || {
        worker.thread().unpark();
        assert_eq!(next(), Update::State(State::Connecting));
        let (mut peer, _) = listener.accept().unwrap();
        expect_request(&mut peer, "window-rules/events/watch");
        peer
    };
    let mut peer = accept();
    write_frame(&mut peer, &json!({"error":"unsupported"})).unwrap();
    assert_eq!(next(), Update::State(State::Disconnected));
    for generation in 0..=2 {
        let mut peer = accept();
        write_frame(&mut peer, &json!({"result":"ok"})).unwrap();
        assert_eq!(next(), Update::State(State::Syncing));
        expect_request(&mut peer, "views");
        if generation == 0 {
            peer.write_all(&[5, 0, 0, 0, b'[']).unwrap();
            drop(peer);
            assert_eq!(next(), Update::State(State::Disconnected));
            continue;
        }
        write_frame(&mut peer, &json!([generation])).unwrap();
        assert_eq!(next(), Update::Ready(json!([generation])));
        write_frame(&mut peer, &json!({"event":"changed"})).unwrap();
        assert_eq!(next(), Update::Event(json!({"event":"changed"})));
        if generation == 1 {
            drop(peer);
            assert_eq!(next(), Update::State(State::Disconnected));
        } else {
            drop(subscription);
            assert_eq!(peer.read(&mut [0]).unwrap(), 0);
            break;
        }
    }
    worker.join().unwrap().unwrap();
}
