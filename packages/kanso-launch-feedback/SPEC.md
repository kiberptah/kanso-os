# Launch feedback

Wayfire overlay plugin, no CLI or input surface. Kanso Launcher (including
taskbar requests) and the AppImage handler send a native 32-bit
child PID to $XDG_RUNTIME_DIR/kanso-launch-$WAYLAND_DISPLAY. Never send a
command line. The plugin displays one ring while any launch is pending,
tracks the cursor across outputs and leaves the cursor and input untouched.
Remove a request on child exit, a matching toplevel (including a descendant)
or ten seconds. Only launchers report errors. A timeout is silent.
Thunar launches use local feedback and never request a ring, including
through GIO and the AppImage handler.

In an isolated Wayfire session verify movement, unrelated and matching
windows, concurrent launches, early exit, timeout and plugin removal.
