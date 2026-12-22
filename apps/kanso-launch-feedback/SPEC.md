# Launch feedback

Headless library for Kanso Launcher and the AppImage handler. No CLI or
daemon. After a successful spawn, send just the child PID (native u32) to
the per-display Wayfire plugin. Never wait for a reply, retry a launch or
send paths, arguments or environment. Missing receivers are harmless.

Run cargo test without a display. Verify the datagram and absent receiver.
See the [compositor contract](../../packages/kanso-launch-feedback/SPEC.md)
for integration checks.
