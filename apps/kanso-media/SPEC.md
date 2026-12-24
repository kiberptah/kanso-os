# Kanso Media

A global GTK3 layer-shell capture and audio panel on the focused output.
The capture and export engine lives in kanso-media-core. The C helper
delivers independent output and single-toplevel frames. Use the shared
Wayfire settings for every binding. No game injection or new hotkey daemon.

## Behavior

* Start instant replay automatically at session login. Buffer the selected
  display and a selected application window separately in the private runtime
  directory. Hold the last minute on open. Stay with that window across
  focus changes. Never use desktop frames as a fallback for a missing app.
  Remember Include desktop (off initially), duration and audio preferences.
  Microphone capture needs separate consent from system mute. Clear replay
  on lock, disable or session end. After lock, keep automatic buffering suspended until the next explicit overlay invocation and dismissal. Disable in Replay settings to stop for the session.
* Record forward, pause, resume and stop. Show capture activity even when
  the panel is closed, including a floating top-right blinking red recording
  widget (`kanso-media-recording`) with elapsed time and pause/stop controls.
  Allow trimming and saving a frame. Keep Print
  and Ctrl+Print, and offer extra screenshot modes, delay and cursor.
  Put video under Videos/Captures and images under Pictures/Screenshots.
  Keep recent captures available for opening, copying and annotation.
  Clicking a saved screenshot or video notification selects that file in Thunar,
  even with a clipboard or audio warning. Dismissal and clipboard-only
  screenshots must never open a file manager.
* Provide output, mixer, microphone, playback, optional pinned performance
  metrics, shortcut hints and a Wayfire-backed key editor. Keep unavailable
  metrics explicit. Use Kanso UI controls and live light and dark palettes.

## CLI and acceptance

Run kanso-media with toggle (default), save, record, pause, mic-mute,
status, lock, daemon, --check or --dry-run. Verification flags must work
without a session. Test the core without a display. Exercise controls on
isolated Wayfire, including source loss, close and reopen, pin, off, lock,
missing audio, short buffers, both export choices and rebinding. Verify
saved media with ffprobe. A second daemon must not take over the socket.
No streaming service, cloud upload or permanent desktop archive.

## Capture and controls

The session starts the Media service with both desktop layers hidden.
Paint the first frame off screen once. Discover replay sources asynchronously,
retrying until a display and the first eligible window are available. Super+G uses a lightweight socket client. On open, signal all
capture producers to stop before mapping the layers. Let video encoders
finish and enumerate sources in the background. Defer early capture actions
until fresh sources are ready. Discard pending actions on dismissal and
ignore obsolete discovery results.

Use an always-on tinted, non-blurred backdrop on the excluded
`kanso-media-backdrop` layer so the desktop dims cleanly behind the panel
without blurring or casting an outer glow/halo. Keep the global blur
configuration unchanged.

Map the raised panel after the backdrop submits its first buffer. Give the
floating frame an elevated fill, a crisp edge and top bevel with no outer
shadow margin. Clicks outside the panel dismiss Media.

Open on two separately framed surfaces in a single transparent layer.
The left has neutral Record / Save replay and Full screen / Region tiles
with a 2:1 split and a top border on each lower action, plus system microphone mute. Below, inset the Include
desktop and Include voice switches and offer Include app and Include
system sounds. Enable both playback switches by default. Apply these choices to replay exports and new recordings.
Voice is independent of system mute, off at login and reset on lock.
Its buffer changes when capture resumes. The system monitor contains
the app, so enabling it includes app playback once. Excluding app audio
excludes the mix as well. Retain playback preferences across sessions.
Align Captures and Screenshots under their tiles and filter before limiting
the recent list. The right panel lists active playback streams with individual
mute, sliders and percentages above the fixed output selector and master.
Keep audio I/O off GTK's main thread and refresh only while mapped.

The gears open Capture, Replay, Sound and Performance settings. Keep these
tabs at a stable size and restore the compact layout on Back. Expose
shortcut editing there. Opening pauses capture to exclude the overlay.
Keep the last 60 seconds until dismissal. Replay settings select 15, 30
or 60 seconds, let users stop buffering to change sources and offer Trim
and Save frame. A manually selected source retains its held footage until dismissal or lock.
Automatic replay retries a lost source, preserving continuous display history
on the same output. A first-frame display timeout retries only that stream,
keeping the window timeline intact. Discard old window and app tracks before attaching
a different window. Never substitute a display for an unavailable window.

Window and display are separate Wayland image-copy sessions. Replay stores
bounded one-second segments in the private session runtime directory. App
audio follows one selected playback stream. A unique matching application
name is preselected when available. An absent or closed stream leaves a
silent gap. The default system mix includes app playback once.
The microphone buffer starts off each time. Dismissing Media resumes a
manual recording unless paused. Lock stops and finalizes manual recordings,
cancels pending screenshots and drops replay. If a recording export fails,
retain the original segment directories and CSV lists in Videos/Captures.

The settings shortcut reminder and all six actions on the Shortcuts page follow
the active Wayfire configuration, including changes from Kanso Settings
via Wayfire Config Manager. Esc cancels editing, Backspace clears, and
Restore reads the packaged default. Save only the edited binding. Reject
conflicts and ambiguous slots. Existing custom bindings take precedence
during upgrades.

Pin shows a click-through performance widget. Hide it during desktop
capture, including replay. App FPS and milliseconds measure actual buffer
submissions to the focused toplevel through the Wayfire plugin. They can
differ from in-game or presentation counters. Stop sampling while hidden.
Show a dash when the app is idle, a sensor is unavailable or the plugin
is disabled. CPU and memory are system-wide. Use load and temperature
from the same GPU.

## Verification

From the repository root, build the Rust workspace and both native helpers.
Run these checks on a host with the desktop dependencies installed.

```sh
cargo build --locked --manifest-path apps/kanso-media/Cargo.toml
make -C apps/kanso-media/capture check
make -C apps/kanso-media/performance check
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/audio.py
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py --full
```

The test stalls discovery and checks opening and dismissal before the probe
finishes. With the shipped Wayfire blur configuration, check the tinted
non-blurred desktop edge, zero outer glow around the panel and panel text
contrast on first and repeated opens.
The full replay test covers a red window with a blue fullscreen client, uses
the shipped shortcuts, checks the duration and decoded pixels of both
exports, then verifies the saved desktop preference and lock cleanup.
