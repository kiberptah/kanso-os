# Kanso Media

A global GTK3 layer-shell capture and audio panel on the focused output.
The capture and export engine lives in kanso-media-core. The C helper
delivers independent output and single-toplevel frames. Use the shared
Wayfire settings for every binding. No game injection or new hotkey daemon.

## Behavior

* Leave instant replay off unless explicitly enabled. Use one global preference
  for all apps and the desktop. Remember the choice
  across logins. Buffer the selected
  display and the foreground window separately in the private runtime
  directory. Keep buffering the last minute while Media is open. Follow focus for automatic replay. Keep an
  explicitly selected replay window pinned. Remember the App video choice
  (on for new profiles), duration and audio preferences. Preserve existing
  desktop choices using the inverse of the stored desktop flag.
  Microphone capture needs separate consent from system mute. Clear replay
  on lock, disable or session end. After lock, keep automatic buffering suspended
  until the next explicit overlay invocation and dismissal. Remember Disable
  across restarts. While disabled, keep shortcuts available
  without background video or audio capture. Manual recording still works
  and stopping it leaves replay disabled.
* Record forward, pause, resume and stop. Show capture activity even when
  the panel is closed via a floating top-right blinking red
  widget (`kanso-media-recording`) with elapsed time and pause/stop controls.
  For region MP4s and GIFs, center the widget on the selection with an
  8 px gap below, moving above when it would run off the display. Clamp it
  to the screen if neither side fits. Verify both positions on Wayfire.
  Outline active MP4 and GIF regions with a steady, click-through 2 px
  urgent-red frame outside the selection. Move an edge inward only where
  the screen ends. Exclude the frame from the saved image along with the
  controls. Hide the outline during pause and remove it on stop or lock.
  Keep the widget visible on screen and out of both window and desktop videos.
  For desktop recordings use the Media Wayfire plugin's separate scene render
  without the recording layer, preserving the live content beneath it. If the
  plugin is unavailable at source selection, hide the widget during desktop
  recording. Never switch to an unfiltered output mid-recording.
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
retrying until a display and the first eligible window are available. Super+G uses a lightweight socket client. Before mapping, stop manual recording producers and any replay without
filtered output. Keep clean replay producers running. Let video encoders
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

Open on three separately framed surfaces in a single transparent layer.
Performance on the left and the mixer on the right share the same size.
On narrow displays place both below Capture inside a scrolling container.
The center has Record above Replay and Region. Center the save and record
icons above their respective single-line labels. Full screen sits above Region
and GIF. Keep the 2:1 tile split, lower dividers and system microphone mute.
Record region and GIF close the overlay and let the user drag on one
unrotated output. Escape cancels. Crop before encoding, never store a
full display or alternate window in the region session. Pause replay and
start a fresh buffer after recording. Reuse manual pause, resume and stop.
Region MP4 follows recording quality and audio settings, fitting the selected
area within the preset without upscaling and rounding down to even dimensions.
GIF is silent and loops. Default to original pixels at 20 fps with lossless
RGB staging and a separate palette per frame. Offer original and half size
at 10 fps in Video settings. Show both formats under Captures.
Below, show a compact Video: selector (Screen / App) and
an Audio: row with icon-labeled App, System and Mic switches. Give the pair
6 px of extra space above and below. Keep the video selector left-aligned at
its natural width, independent of the audio row. While recording,
place Pause or Resume beside the folder buttons. Verify System stays available and retains its state
when switching between App and Screen video. Enable both playback switches by default. Apply these choices to replay exports and new recordings.
Mic defaults off. Remember the choice across locks and logins independently of system mute.
Apply mic consent to new replay footage immediately. The system monitor contains
the app, so enabling it includes app playback once. Excluding app audio
excludes the mix as well. Retain playback preferences across sessions.
Copy videos as native GTK file URIs so Wayfire can identify the source and
export the selected file to Flatpak recipients on paste. Verify the URI
survives closing the overlay. Keep screenshot copies as PNG data.
Center feedback 16 px below the current panel for five seconds. Use a
separate transparent surface in the excluded backdrop namespace so clicks
never raise the tint above the panel. Keep informational popups click-through
with a soft shadow. Slide down
from behind the panel over 190 ms, reaching full opacity before settling.
Reverse on dismissal. With GTK animations disabled show the result immediately.
Every message restarts both the entrance animation and the timeout.
Show “Saving...” immediately when Save replay or Save last is requested,
before the capture worker flushes frames. Stop immediately shows “Saving
recording...” and keeps it on the open panel through the Stop-to-Record
refresh and long exports until the result, navigation or another message.
Use a short transient notice for the desktop shortcut when Media is closed.
Keep the final result actionable. Verify the popup emerges below the panel
edge and copying from the grid or viewer never moves or resizes the panel.
Align Captures and Screenshots under their tiles and filter before limiting
the recent list. Show real thumbnails in both grids and duration on video thumbnails.
Show one non-interactive spinner card per video export. Refresh the grid on
success or failure without closing an active viewer. Show recording age
beside file size and local date and time down to seconds in video previews.
Preserve the start time on new MP4s via modification time. Fall back to
existing file timestamps for older captures. Track Captures and Screenshots
visits independently. The first visit establishes a baseline. Mark arrivals
with a green New badge. Reveal the badges from oldest to newest within
one second, immediately with GTK animations disabled. Keep badges across
grid refreshes and preview navigation until the next visit.
Offer Copy and Show in folder in the grid and viewer. Right-click either
the card or preview to move the file to Trash. Offer Undo beside “Moved to Trash”
for the exact video or screenshot until dismissal. Restore without overwriting,
offering Cancel and numbered Save as New on conflict. Refresh the grid on success
and report failure without permanent deletion. Preview a selection inside
its folder with previous, next and open-in-app actions. Start videos muted
with pause, seek, replay and sound controls. Back or Escape restores the
grid and its scroll position. Stop playback on navigation or dismissal
and keep instant replay buffering throughout.
The right panel lists active playback streams with individual
mute, sliders and percentages above the fixed output selector and master.
The master wheel adjusts five points per step, ignoring duplicate emulated
events and stale sound snapshots. The wheel over a stream scrolls the list.
Keep audio I/O off GTK's main thread and refresh only while mapped.

When disabled, show a dimmed, clickable “Replay is off” action in place of Save replay.
Open Capture and replay directly without enabling capture. Show the saved global
preference even during source recovery. Test enabling from home, closing
the focused app and opening another without toggling replay again.

The center gear opens one scrollable Capture and replay page with replay
preview, 15/30/60 second clip length, Trim, Save frame, quality, sources
and screenshot defaults. Keep shortcut editing in the footer. Open microphone
and playback controls directly from the mixer. Back restores all three panels.

With version 3 of the Wayfire clean output protocol, keep the ring running
throughout Media, including the home panel, settings and libraries. Preserve
the selected target while the panel is open. Decode previews from private
copies of completed segments. Never let a preview own a rolling slot.
Update Save last twice per second from encoded footage up to the selected
clip length. Show 0:00 and disable Save until footage exists. Each quick
save uses the latest interval. Freeze for Trim and resume on leaving it.
Record keeps Media open by default. Remember “Close overlay when recording
starts” in Output & defaults. While open, start immediately for app capture
or a filtered desktop. Refuse unfiltered desktop capture with the panel visible.
Closing the panel continues the recording. Reopening still pauses it. Hold replay on older
compositors and never fall back to unfiltered capture over the visible panel.
Verify unchanged producers across open and close, live timing after saving,
stable Trim footage, and clean clips while both the panel and pin are visible.

Automatic replay retries a lost source, preserving continuous display history
on the same output. A first-frame display timeout retries only that stream,
keeping the window timeline intact. Keep exact Wayland window IDs on video and application audio
segments. Check foreground identity again on opening Media or using a
capture shortcut. Keep the held target stable until dismissal. Focus probes
run off GTK every 200 ms and refresh audio discovery at least every ten
probes. Short visits may have no frames.

Automatic replay and desktop recordings use at most one output and one
window video producer. A recording supplies replay while active. Switching
focus rotates the window producer, leaving the display clock running.
App video captures only the selected window and filters the full held interval, including previews,
trim and saved frames. Use black before the first safe video frame and
freeze the last safe frame across gaps. Refuse exports with no safe frames.
Never use desktop pixels to reconstruct window footage. This replay
preference controls exports, not what the rolling buffer collects.

Starting a window-only recording pins its window. Enabling the restriction
during desktop recording discards unrelated footage from the entire recording
and pins the target for the remainder. The recording cannot widen again.
System includes all playback for either video source, even after restricting
a recording. App alone uses only matching audio. Monitor up to four isolated
playback inputs, prioritizing the focused window. Automatic association requires
one window and one active playback stream with matching app ID and application
name. Missing or ambiguous matches leave silence. Voice consent stays separate.
The default desktop mix includes app playback once.
Center microphone audio in recordings and replays by averaging both inputs
before mixing with stereo playback. Verify equal voice levels from either
single-sided input and preserve left/right separation for playback.
Dismissing Media resumes a
manual recording unless paused. Lock stops and finalizes manual recordings,
cancels pending screenshots and drops replay. If a recording export fails,
retain the original segment directories and CSV lists in Videos/Captures.

The settings shortcut reminder and all six actions on the Shortcuts page follow
the active Wayfire configuration, including changes from Kanso Settings
via Wayfire Config Manager. Esc cancels editing, Backspace clears, and
Restore reads the packaged default. Save only the edited binding. Reject
conflicts and ambiguous slots. Existing custom bindings take precedence
during upgrades.

Pin shows a click-through performance widget. Remember Pin across logins, including when capture temporarily hides the widget. Place RAM directly below
CPU in both the pinned widget and Performance panel. Keep GPU readings
below FPS and frame time in the widget. Color FPS against
the widget monitor's refresh rate with accent at 95% or higher, neutral
from 60% to below 95%, urgent below 60% and no badge fill for unknown data. Keep it visible during replay and
recording. Exclude it together with the recording controls, backdrop and
Media panel in the compositor's private capture render. Suppress it during
screenshots or desktop capture without this filtering capability. App FPS and milliseconds measure actual buffer
submissions to the focused toplevel through the Wayfire plugin. They can
differ from in-game or presentation counters. Stop sampling while hidden.
Show a dash when the app is idle, a sensor is unavailable or the plugin
is disabled. CPU and memory are system-wide. Show the hottest available CPU package temperature in °C in both the panel and pinned widget. Prefer AMD Tdie over Tctl when available. Use load and temperature
from the same GPU.

## Video encoder and frame pacing

Capture settings offer separate replay and recording presets of 720p30,
1080p30 and 1080p60. New profiles use 60 seconds at 720p30 for replay and
1080p60 for recording. Migrate the previous single quality to both presets.
Limit software encoding and capture on a discharging system battery to
720p30. Check power at capture start and when resuming replay. Keep the
manual recording's settings across pauses. Apply new settings when replay
resumes. When a clip spans different formats, export at the lowest preset
and preserve the window-only timeline across the transition.

Automatic prefers the capture GPU. Offer CPU and individual GPUs in Capture
settings. Probe each render node off the UI thread with
`kanso-media-capture probe RENDER_NODE` and offer GPUs that can open an
H.264 encoder. Remember the device by bus address across DRM renumbering.
If unavailable, retry automatic selection. For an explicitly selected AMD
GPU on an NVIDIA source, try the staged NV12 transfer described below.
Other cross-device paths can use shared memory. Report the saved replay
preference in `replay_enabled` and effective per-stream encoders and formats
in `encoders` in `kanso-media status`.

The native helper writes one-second Matroska segments directly in its private
working directory. Media sets KANSO_MEDIA_ENCODE to replay (64 slots with a
63-entry CSV) or record (unbounded). Without that variable, retain the raw
BGRA diagnostic stream and PNG screenshot interface. KANSO_MEDIA_SOFTWARE=1
forces CPU encoding for diagnostics.

Use the source device and advertised DMA-BUF modifiers. On NVIDIA, scale the
imported image into an OpenGL texture for NVENC. On VA-API devices, use the
video processor to scale and convert into an encoder surface. Both paths
avoid a raw CPU readback. Fall back to shared memory on unsupported imports
and transforms. Probe hardware encoders at runtime and retain libx264 when
hardware is unavailable. Never substitute a different capture source.

In Automatic, set KANSO_MEDIA_VAAPI_DEVICE in the daemon environment to opt into a
specific encoder, for example the integrated GPU's /dev/dri/by-path/*-render
link. By default both streams use shared memory so the encoder need not understand
another GPU's tiled buffers. Convert directly to NV12 when the image needs
no bars or rotation and reuse the uploaded surface on unchanged ticks.
If the device cannot open an H.264 encoder, log a warning and use automatic
selection. KANSO_MEDIA_SOFTWARE takes precedence. Leave the override unset
for the default source GPU path.

With an explicit VA-API encoder, KANSO_MEDIA_GPU_TRANSFER=1 opts into
NVIDIA-side scaling and BT.709 NV12 conversion on OpenGL 4.4 or later.
Rotate three DMA-BUF capture targets and fenced readback buffers. Transfer
only the NV12 payload through system memory and upload it to VA-API.
Drain submitted frames in timestamp order before reuse, resize, fallback
and shutdown. Unsupported source devices, formats, imports and transforms
retain the shared-memory path. The option has no effect on automatic
encoder selection, forced software encoding, raw video or PNG captures.

Use damage and the frame clock to avoid rescaling and encoding identical
frames while idle. Preserve the first and last ticks of each second and
flush the final partial second on stop. Test static packet counts, keyframes,
decoded colors and duration on both automatic and forced software paths.

## Verification

From the repository root, build the Rust workspace and both native helpers.
Run these checks on a host with the desktop dependencies installed.

```sh
cargo build --locked --manifest-path apps/kanso-media/Cargo.toml
make -C apps/kanso-media/capture check
make -C apps/kanso-media/performance check
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/audio.py
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py --regions
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py --policy
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py --full
scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py --stress
```

The optional NVIDIA benchmark uses SDL2, OpenGL and nvidia-smi. Run it
from the repository root with the target GPU render node and the binaries
under test first on PATH. Confirm that the renderer matches GPU 0. It runs
nine uncapped and six 90 FPS passes, reporting frame time, sampled Media
process CPU time and device-wide GPU and encoder utilization. Keep other
workloads stable. This synthetic test does not predict a particular game.

```sh
scripts/run-isolated-session.py -- env WLR_RENDER_DRM_DEVICE=/dev/dri/renderD129 \
    PATH="$PWD/apps/kanso-media/target/debug:$PWD/apps/kanso-media/capture:$PATH" \
    python3 apps/kanso-media/tests/benchmark.py
```

For an interleaved comparison with an AMD iGPU, append
`--compare-amd /dev/dri/by-path/<integrated GPU>-render` to the benchmark
command. Keep WLR_RENDER_DRM_DEVICE on NVIDIA. The 25 passes include
replay off, automatic encoding and AMD encoding at both qualities. Require
advancing encode counters from both AMD clients and report packet counts
from completed one-second segments. To check the override, software priority
and fallback separately, run the capture test with the device inside the
isolated environment.

```sh
scripts/run-isolated-session.py -- env WLR_RENDER_DRM_DEVICE=/dev/dri/renderD129 \
    KANSO_MEDIA_VAAPI_DEVICE=/dev/dri/renderD128 PYTHONPATH="$PWD" \
    python3 apps/kanso-media/capture/test_capture.py
```

Add `--compare-transfer` alongside `--compare-amd NODE` to run 56 passes.
At each quality compare NVENC, shared-memory VA-API and GPU-converted
VA-API in all six orders uncapped, then two opposite orders at 90 FPS.
Each block also measures replay off. Verify the selected path in both
encoder logs, measure the last three complete segments and count distinct
decoded frames in a complete second after timing. Set
`KANSO_MEDIA_GPU_TRANSFER=1` inside the isolated capture test above to
exercise the new path and its fallback.

The region test cancels the picker, then verifies both buttons, dimensions, duration, color and silent output.
The policy test checks idle startup, enables and disables replay, restarts the daemon and records manually.
Check the effective format and absence of idle capture processes before and
after recording. The overlay test stalls discovery and checks opening and dismissal before the probe
finishes. With the shipped Wayfire blur configuration, check the tinted
non-blurred desktop edge, zero outer glow around the panel and panel text
contrast on first and repeated opens.
The full replay test covers a red window with a blue fullscreen client, uses
the shipped shortcuts, checks the duration and decoded pixels of both
exports, then verifies the saved desktop preference and lock cleanup.
Check visible desktop controls across pause and resume with grim and decode
the same corner in the exported video to verify unobstructed content.

Stress capture uses 20 windows and 20 playback streams at 1080p60, switches
focus 100 times, restricts an ongoing recording, checks producer counts and
sampled resident memory, and checks decoded center pixels in every frame.
Run the ignored core export tests under the isolated session helper to check
leading black frames, frozen gaps, trailing holds, app isolation and full system audio on window exports.
