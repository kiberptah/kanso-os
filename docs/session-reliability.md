# Desktop session reliability

## Check the live session

Run `kanso-doctor` as the desktop user. The default probe is read-only and
leaves an idle document portal inactive. `kanso-doctor --json` returns
`ok`, `checks` and `restarted`. An error exits 1. Warnings include a daemon
running outside its expected service or an application that still has an
older document mount. Save work and reopen the affected app when convenient.

The doctor reads the services wanted by `kanso-session.target`, checks the
user manager's display and activation environment and probes each Kanso
IPC service with its own status request. It checks the peer's UID and PID,
looks for stale surface state and inspects mounted GVFS and AppImage
filesystems. The document check compares the D-Bus reply to the current
runtime directory, the kernel mount table and the device of the accessible
`by-app` directory. A successful D-Bus reply alone cannot prove readiness.

For the taskbar, opacity watcher, notifications, window menu and switcher, the doctor
also checks the Wayfire subscription. `connecting` and `syncing` produce
warnings. `ready` means the watch was acknowledged and the subscriber
finished restoring state. A disconnected subscription, missing state or
stale owner produces an error. Subscribers retry automatically. These
diagnostics never trigger a service restart, even with `--fix`.

The opacity watcher reports `alpha-unavailable` if Wayfire has no alpha
method. This warning leaves the subscription active. The watcher retries
when a window is mapped, changes focus or enters or leaves fullscreen.
A successful opacity update clears the warning.

The doctor reads `state.wayfire_state` from the notifications status reply,
`status.wayfire_state` from the window menu and `wayfire_state` from the switcher.
The taskbar and opacity
watcher publish `kanso-sfwbar-wayfire.json` and
`kanso-opacity-watcher-wayfire.json` in `$XDG_RUNTIME_DIR`. Each file
contains the process ID (`pid`) and subscription `state`. The process ID
must match the service's `MainPID`. These files change on transitions,
so a long period without desktop activity never expires a healthy watch.

`kanso-doctor --fix` rechecks failures before making a single repair attempt,
then verifies the result. It can restart the launcher, volume popup, window
menu or switcher for a missing or refused socket. A portal that answers
with a missing mount is eligible only when no Flatpak instances are running.
Repairs share a 30-second cooldown. Ambiguous probes, timeouts, an unexpected
bus, and private test sessions cannot authorize repairs. The doctor never
removes application locks, resets the compositor or ends the login session.

## Launch and recovery

Taskbar pins and New Window desktop actions ask the launcher to start the
indexed desktop entry. A missing or unstartable launcher, or an explicit
decline, allows a local fallback; unresolved applications still fall back
to executable lookup. An uncertain reply cannot trigger a second launch and
produces a warning notification instead. Early launch failures also produce
a short notification. Inspect launcher-side errors locally with
`journalctl --user -u kanso-launcher.service -b` and taskbar handoff
warnings with `journalctl --user -u kanso-sfwbar.service -b`. Application
stderr can contain private information, so review it before sharing.

Before closing a Flatpak, Restart verifies its deployment, instance and
portal. `kanso-doctor --check-portal` may activate an idle document portal
and never restarts it. Keep the existing instance open if preflight fails.
A restored host mount cannot replace a mount inside a running sandbox.

The patched document portal holds a runtime-directory lock until shutdown.
A competing bus cannot displace an existing healthy mount. On Linux mount
table changes wake the portal even when a sandbox pins an old FUSE device.
An external detach exits with status 21, the one status configured for
automatic recovery. The unit allows two starts in 30 seconds. When updating
an active desktop, leave a healthy portal running until the next session to
preserve existing file access. New activations immediately use the installed
binary, including the protection for an older owner without a lock.

If `xdg-document-portal.service` does start or restart while Flatpaks are
already open, a systemd drop-in runs `kanso-doctor --notify-stale-flatpaks`
to warn the user which open apps still hold an older document mount and need
to be quit and reopened. Wayfire's `portal-dnd` bridge also checks the target
Flatpak's `/run/flatpak/doc` mount device on file drop and paste, sending a
rate-limited desktop notification instead of letting the app fail silently or
report an empty file.

## Exercise changes in isolation

Start the entire desktop test inside the helper. It sets up a temporary
home and XDG directories **before** starting D-Bus. A client cannot change
the activation environment of an already running private bus by exporting
`XDG_RUNTIME_DIR`. The helper checks the caller's existing mounts and socket
identities at exit and cleans up adopted processes and private mounts.
Use it with trusted code only. The test still shares the user's UID and
can access host files and processes.

From the repository root on Kanso OS, run the following against the installed
binaries, or substitute the candidate binaries from an extracted package.

```sh
python3 -m unittest scripts.tests.test_session_doctor scripts.tests.test_session_isolation scripts.tests.test_sfwbar_launch
scripts/run-isolated-session.py -- python3 scripts/tests/test_document_portal.py /usr/lib/xdg-document-portal
scripts/run-isolated-session.py -- python3 scripts/tests/test_launcher_session.py /usr/bin
```

The portal regression deliberately detaches only a private mount. The
launcher regression uses a headless Wayfire display, a private notification
service and a stand-in for the systemd user manager. It verifies the real
CLI and GTK daemon, working directory, action dispatch, socket ownership,
stderr forwarding and notification content.

## Exercise Wayfire recovery

Run `make test-wayfire-ipc` with the patched Wayfire and sfwbar installed.
To check a staged taskbar before installation, pass `SFWBAR=/path/to/sfwbar`.
The target runs the [headless client tests](../apps/kanso-wayfire-ipc/SPEC.md),
then tests the five Rust subscribers against a controlled endpoint. It also
runs the real taskbar under headless Wayfire, switches layouts, interrupts
the event stream and verifies ordered delivery to a paused subscriber.
The keyboard test delivers a Shift event during a switch and withholds the
layout event. The taskbar must settle conflicting replies with a fresh read
without repeating the switch. An open language menu must track the available
layouts even when the keyboard disappears and returns.
Each desktop test uses a disposable session. Run these checks when changing
the shared protocol, a subscriber or the compositor's IPC handling.

## NVIDIA VRAM history

On NVIDIA sessions, `kanso-vram-log.service` samples framebuffer memory
every 15 seconds via `nvidia-smi`. Inspect `$XDG_STATE_HOME/kanso/vram`
(default `~/.local/state/kanso/vram`) after a crash. The private JSON Lines
files persist across logins. Read older numbered files first, highest suffix
first. Timestamps use UTC and memory values use MiB.

- `usage.jsonl` records total, used and free memory per GPU, with processes
  sorted by reported usage. It keeps three files of about 4 MiB each.
- `pressure.jsonl` captures the current sample and up to four preceding
  samples when a GPU first reaches 90% used/total, including on startup.
  It rearms below 90% and keeps two files of about 1 MiB each.

Process names come from Linux comm, without command arguments. The driver
can reserve memory or omit per-process figures. Short spikes between samples
can go unseen. Sampling errors go to the user journal and retry after a minute.
