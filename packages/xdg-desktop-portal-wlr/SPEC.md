# Kanso wlroots portal backend

Keep the pinned Arch backend, service, chooser and CLI behavior. Backport
[upstream frame cancellation](https://github.com/emersion/xdg-desktop-portal-wlr/commit/5724a432fc95690aef19e55e62178d71b60d0cbb)
to 0.8.4. Drop the patch when updating to a release containing that fix.

When PipeWire pauses a stream or removes its current buffer, destroy the
outstanding Wayland frame before another capture can start. Retain the
session and leave unrelated buffers alone. The package check exercises
both paths with mock protocol endpoints and checks repeated cleanup.

The desktop config package owns the notification hooks and service drop-in.
Normal stream teardown releases one reference. Service exit releases all
remaining screen-share references, even after a protocol error.
