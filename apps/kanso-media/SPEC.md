# Kanso Media

A global GTK3 layer-shell capture and audio panel on the focused output.
The capture and export engine lives in kanso-media-core. The C helper
delivers independent output and single-toplevel frames. Use the shared
Wayfire settings for every binding. No game injection or new hotkey daemon.

## Behavior

* Start with instant replay off. On explicit enable, buffer the selected
  display and a selected application window separately in the private runtime
  directory. Hold the last minute on open. Stay with that window across
  focus changes. Never use desktop frames as a fallback for a missing app.
  Remember Include desktop (off initially), duration and audio preferences.
  Microphone capture needs separate consent from system mute. Clear replay
  on lock, disable or session end. Never auto-enable capture at login.
* Record forward, pause, resume and stop. Show capture activity even when
  the panel is closed. Allow trimming and saving a frame. Keep Print
  and Ctrl+Print, and offer extra screenshot modes, delay and cursor.
  Put video under Videos/Captures and images under Pictures/Screenshots.
  Keep recent captures available for opening, copying and annotation.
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
Paint the first frame off screen once without sampling devices or capturing
content. Super+G uses a lightweight socket client. On open, signal all
capture producers to stop before mapping the layers. Let video encoders
finish and enumerate sources in the background. Defer early capture actions
until fresh sources are ready. Discard pending actions on dismissal and
ignore obsolete discovery results.

In Capture settings, independent Tint and Blur switches default to on.
Read the previous Blur preset as both on, Tint as tint alone and Clear as
both off. Apply each change immediately and save both flags. Tint strengthens
the active window material toward its opaque color. Wayfire applies its
acrylic pass across the entire `kanso-media-shade` layer even at zero tint.
With blur off, use the excluded `kanso-media-backdrop` layer. When both
effects are off use an opaque popover with no outer shadow. Keep the
global blur configuration unchanged.

Map the raised panel after the backdrop submits its first buffer, including
on namespace changes. Give the floating frame an elevated fill, a bright
edge and, when effects are enabled, an outer shadow. Clicks over the shadow or outside the panel
dismiss Media even when both effects are off.

Use the shared segmented switcher for Capture, Replay, Sound, Performance
and Library. Keep the switcher and shortcut footer in place across tabs.
Open on Capture with large actions for recording, screenshots and the
system microphone. Center the options beneath each action and show replay
status in a separate row. Use the same section headings across tabs.
Let users adjust recording and screenshot options
independently. Show live readings in a grid while keeping the pinned widget
compact. Check stable geometry on every tab, shadow dismissal, and untouched
desktop pixels around the panel with both effects off.

Select Set up instant replay to start buffering. Leave the panel to begin
or resume capture. Opening the panel pauses capture so its contents stay
out of the video. Reopening holds the last 60 seconds until dismissal.
The arrow beside Save selects 15, 30 or 60 seconds. Trim adjusts the
in and out points, and Save frame exports the current preview at video
resolution. Closing a source stops buffering. Its held footage remains
available until the next dismissal or lock.

Window and display are separate Wayland image-copy sessions. Replay stores
bounded one-second segments in the private session runtime directory. App
audio follows one selected playback stream. A unique matching application
name is preselected when available. An absent or closed stream leaves a
silent gap. The separate system mix requires explicit selection for export.
The microphone buffer starts off each time. Dismissing Media resumes a
manual recording unless paused. Lock stops and finalizes manual recordings,
cancels pending screenshots and drops replay. If a recording export fails,
retain the original segment directories and CSV lists in Videos/Captures.

The shortcut reminder and all six actions on the Shortcuts page follow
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
finishes. With the shipped Wayfire blur configuration, check the composited
desktop edge and panel text on first and repeated opens. Verify all four
effect combinations, independent persistence and shadow dismissal.
The full replay test covers a red window with a blue fullscreen client, uses
the shipped shortcuts, checks the duration and decoded pixels of both
exports, then verifies the saved desktop preference and lock cleanup.
