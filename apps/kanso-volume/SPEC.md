# `kanso-volume` — Taskbar-Attached Acrylic Volume Controller for Kanso OS

* **Status:** `MVP`
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + `libpulse` (`pipewire-pulse`) — zero GNOME, libadwaita, Qt, or KDE runtime dependencies.
* **Architecture:** Pure headless library (`kanso-volume-core`) + zero-GTK fast CLI client (`kanso-volume`) + resident hidden GTK3 / `wlr-layer-shell` daemon (`kanso-volume-daemon`).

---

## 1. Design Principles & Attachment Model

1. **Taskbar-Attached Acrylic Popover via `wlr-layer-shell`:**
   * Anchors via `gtk-layer-shell` (`namespace = "kanso-volume"`, `exclusive_zone = 0`) flush against `sfwbar`'s reserved exclusive zone at the tray end of whichever screen edge (`bottom`, `top`, `left`, `right`) the taskbar occupies.
   * Uses a transparent click-outside backdrop (`namespace = "kanso-volume-backdrop"`) with an exact window cutout in its Wayland input region so clicking outside or pressing `Escape` dismisses cleanly while keeping the taskbar itself clickable.
2. **Resident Daemon + Instant Zero-GTK Toggle CLI:**
   * Autostarted hidden by Wayfire (`kanso-volume daemon`, which `exec`s `kanso-volume-daemon`) listening on `$XDG_RUNTIME_DIR/kanso-volume.sock` via event-driven GLib FD watch (zero polling).
   * Clicking the taskbar Sound widget runs the zero-GTK `kanso-volume toggle` binary (auto-spawning the daemon detached if not running).
3. **Native Live `libpulse` (`pipewire-pulse`) Integration:**
   * Integrates `pa_glib_mainloop` directly into GTK's main loop, subscribing to `SINK`, `SINK_INPUT`, and `SERVER` events so taskbar wheel scroll, media keys, and per-app streams stay synchronized in real time with zero polling.
   * Preserves multi-channel sink/stream layouts (mono, stereo, surround) and suppresses incoming echo jitter during active slider drags.
4. **Layout & Interaction Rules:**
   * **Per-App Volumes (Top, Scrollable):** Scrollable list of active audio playback applications with app icon, name/media subtitle, mute toggle, horizontal slider (`0%–100%`), and percentage readout. Scrolling over any slider scrolls the per-app list and never moves a slider.
   * **Master Volume (Bottom, Fixed):** Pinned below a hairline divider at the bottom of the popup with the active output device label, quick-launch button for Kanso Settings Sound (`kanso-settings --page sound` for full device/profile/input/routing control), mute toggle, horizontal slider (`0%–100%`, scroll disabled), and percentage readout.
5. **Unified Kanso Acrylic Design System:**
   * Inherits `@kanso_*` tokens from `~/.config/kanso/tokens.css` and dynamic `rem` typography from `~/.config/kanso/typography.css` with live reload via `kanso-volume reload` and `kanso-theme-toggle`.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-volume daemon [--show-on-start]` | Run the resident hidden GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-volume.sock`. |
| `kanso-volume toggle [--output <name>]` | Toggle volume popup visibility (auto-starts daemon if not running). |
| `kanso-volume show [--output <name>]` | Show volume popup (auto-starts daemon if not running). |
| `kanso-volume hide` | Hide volume popup if visible. |
| `kanso-volume reload` | Reload Acrylic CSS tokens, typography, and taskbar anchor geometry in the running daemon. |
| `kanso-volume status [--json]` | Report daemon reachability, visibility, master volume/mute, and active app count. |
| `kanso-volume quit` | Gracefully stop the running daemon. |
| `kanso-volume check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates paths, theme mode, and taskbar anchor geometry. |
| `kanso-volume list [--json]` | Inspect active audio state (from running daemon if available, or headless summary). |
| `kanso-volume --dry-run` | Headless summary of resolved paths and anchor geometry without opening a window. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Do not bloat the quick popover with hardware card profiles, microphone configuration, or stream-to-sink routing; keep full native Sound Settings (`kanso-settings --page sound`) one click away.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-volume`.
* Headless CLI checks (`kanso-volume check`, `kanso-volume --dry-run`, `kanso-volume list --json`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Live Wayfire verification: daemon attaches flush to `sfwbar`, per-app sliders scroll smoothly without changing values, Master volume stays pinned at bottom, and changes sync live with taskbar scroll (±5%) and middle-click mute.
