# Taskbar activity

Shared GIO client library with no CLI or daemon. Own one Activity per
application process on the GLib main thread. The app ID must match the
Wayland app ID. Missing taskbar or bus must never block an operation.

On the session bus, use path /org/kanso/Taskbar and interface
org.kanso.Taskbar1. Changed(ssd) carries app ID, state (idle, busy,
progress, success, error) and fraction (0 through 1). On Refresh() replay
current non-idle state. Clear on idle or sender loss. Concurrent senders
for an app share a button. Active work takes precedence over results.

Test invalid fractions, clearing, sender loss and replay on bar restart in
an isolated session. Verify a busy icon replaces the artwork, freezes with
reduced motion and leaves no animation active when idle.
