# Wayfire IPC client

This headless Rust library owns Wayfire socket discovery, size-limited JSON
frames, request timeouts and event subscriptions. It has no executable, CLI,
GTK dependency or independent daemon. Apps own the meaning of events and
the state they display. The separate kanso-ipc library owns daemon listeners.

## Recovery contract

Resolve the socket again on every attempt. Prefer the environment and match
the active Wayland display inside the runtime directory. Retry a missing or
closed socket, invalid frame, rejected subscription or failed snapshot with
backoff from 250 ms to 2 s. Reset the delay after 2 s of sustained readiness.
Setup time and rejected snapshot deliveries do not count toward that interval.
Successful Ready delivery allows the next outage to report the same error.
A quiet subscribed socket can stay idle indefinitely.

Wait for a positive subscription reply before asking for a snapshot on the
same connection. The first reply supersedes earlier events. Repeat a multi-
query snapshot if events intervene between replies. Keep snapshot functions
read-only and validate required data. Deliver Ready with the complete result
before delivering later events. A command-only listener can start with an
empty snapshot and must invalidate stale commands on disconnect.

Use watch for a bounded asynchronous stream, subscribe for a worker callback,
or run for a dedicated blocking process. Keep blocking calls off GTK.
Dropping the handle cancels the subscription before closing the update
channel and interrupts an idle read.
One-shot requests return the raw response and never replay a command.

## Acceptance

Run cargo test without a display. Local sockets exercise partial frames,
size limits, missing endpoints, rejected subscriptions, interleaved updates,
disconnects during and after synchronization, fresh snapshots on reconnect,
and cancellation. No test may use a live desktop socket.
