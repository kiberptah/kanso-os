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
   * Integrates `pa_glib_mainloop` directly into GTK's main loop, subscribing to `SINK`, `SOURCE`, `SINK_INPUT`, and `SERVER` events so taskbar wheel scroll, media keys, output switching, default microphone mute, and per-app streams stay synchronized in real time with zero polling.
   * Enumerates all playback sinks (`pa_context_get_sink_info_list`) including Kanso audio-routing metadata (`kanso.managed`, `kanso.parent_node`, `kanso.parent_channels`) and the default non-monitor input source (`pa_context_get_source_info_list`).
   * Preserves multi-channel sink/stream layouts and Left/Right channel balance by reading peak volume (`pa_cvolume_max`) and scaling writes via `pa_cvolume_scale` (falling back to `pa_cvolume_set` only when starting from `0%`), and suppresses incoming echo jitter during active slider drags.
   * Honors `[sound] over_amplification` from `~/.config/kanso/sound.ini` (`100%` standard ceiling, `150%` boosted ceiling with a subtle `100%` scale mark) and `policy.hide_split_parent_nodes` (default `true`) from `~/.config/kanso/audio-routing.json`, reloaded live on show, reload, and file watch events.
4. **Layout & Interaction Rules:**
   * Share the `kanso-ui` sliders, icon actions, focus cues and flat selection with Settings. Use a section heading for Applications and the larger body role for app and output names. Keep the shared library in the source archive via `scripts/stage-volume.sh`. Studio remains optional at runtime.
   * In the output list, Up, Down, Home, End, Page Up, Page Down, and keypad navigation browse devices with the shared leading keyboard focus mark (`kanso_ui::focus::side_mark`), Enter or Space selects, and Escape or Tab cancels. All navigation keys are consumed while the drawer is open so sliders behind the scrim are never adjusted. The checkmark (`object-select-symbolic`) and `"Active output device"` accessible description stay on the current device while browsing. Keep the main flyout focused while the drawer is open.
   * **Per-App Volumes (Top, Scrollable):** Scrollable list of active audio playback applications with standard 16 px icons, name/media subtitle, dynamic mute action (`Action::Quiet` / `Action::Destructive` with `"Mute {name}"` / `"Unmute {name}"` tooltip and accessible name), horizontal slider (`0%–100%`, muted via `.ku-muted`), and 5-char percentage readout. Scrolling over any per-app slider scrolls the per-app list and never moves a slider.
   * **Quick Output Switcher, Mic Mute & Master Volume (Bottom, Fixed):** Pinned below a hairline divider at the bottom of the popup:
     * Compact **Output Switcher** header row showing the active output device symbolic icon and friendly name (ellipsized). When only one visible output exists (or the audio server is disconnected), it renders as a non-interactive read-only label; when multiple visible outputs exist, it renders as a `Quiet` action button with a directional chevron (`pan-up-symbolic` / `pan-down-symbolic`). Opening smoothly extrudes an opaque `.kanso-extruded` drawer directly from the selector button (`.seam-bottom` upward by default, or `.seam-top` downward below the button on a top-anchored taskbar when space above is insufficient, matching exact X/width with zero layout shift, hiding raw split parent sinks when `policy.hide_split_parent_nodes` is active and the parent is not default, highlighting the active output with `object-select-symbolic`, and dismissing on selection, Escape, or clicking outside).
     * Compact **Mic Quick-Mute** toggle button beside the Settings gear button (`microphone-sensitivity-high-symbolic` / `microphone-sensitivity-muted-symbolic`, `Action::Destructive` when muted with `"Mute microphone"` / `"Unmute microphone"` tooltip and accessible name, hidden when no physical input microphone is available).
     * Quick-launch button for Kanso Settings Sound (`kanso-settings --page sound` for full device/profile/input/routing control).
     * Master mute toggle (`Action::Quiet` / `Action::Destructive`, `"Mute output"` / `"Unmute output"` tooltip and accessible name), horizontal slider (`0%–100%` or `0%–150%` with a `100%` mark when over-amplification is enabled), and 5-char percentage readout wrapped together in a single continuous scroll-catching area so mouse wheel / touchpad scroll anywhere from the slider through the percentage text adjusts master volume by `±5%` per step (wheel up / right increases and wheel down / left decreases, mirrored horizontally in RTL, deduplicating Wayland emulated discrete events and staying inert while dragging, disconnected, or while the output drawer is open). When the audio server is disconnected, master controls become insensitive without discarding displayed values, the empty state displays `"Audio server unavailable"`, and keyboard focus recovers to an available control if a focused button hides or disables.
5. **Unified Kanso Acrylic & Extruded Surface Design System:**
   * Inherits `@kanso_*` tokens from `~/.config/kanso/tokens.css`, dynamic `rem` typography from `~/.config/kanso/typography.css`, generated shell radii from `~/.config/kanso/geometry.css` / `appearance.ini`, and system-wide `.kanso-extruded` / `.seam-*` / `.kanso-extruded-shell` styling from `~/.config/kanso/extruded.css` with live reload via `kanso-volume reload`, `kanso-theme-toggle`, and file watches.
   * Publishes its live extruded span to `$XDG_RUNTIME_DIR/kanso-extruded-volume.json` for `sfwbar`'s seamless taskbar border cutout and smoothly extrudes (`170ms` ease-out cubic) / retracts (`130ms`) perpendicular to the active taskbar seam, snapping immediately when `gtk-enable-animations` is disabled (reduced motion).

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-volume daemon [--show-on-start]` | Run the resident hidden GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-volume.sock`. |
| `kanso-volume toggle [--output <name>]` | Toggle volume popup visibility (auto-starts daemon if not running). |
| `kanso-volume show [--output <name>] [--player <app>] [--track <title>]` | Focus a unique app slider by name or binary, using the track to disambiguate. Leave ambiguous streams for manual selection. Show volume popup (auto-starts daemon if not running). |
| `kanso-volume hide` | Hide volume popup if visible. |
| `kanso-volume reload` | Reload Acrylic CSS tokens, typography, sound/routing preferences, and taskbar anchor geometry in the running daemon. |
| `kanso-volume set-output <name_or_index>` | Switch the default playback output sink by PulseAudio name, numeric index, or description via IPC. |
| `kanso-volume mic-mute [on\|off\|toggle]` | Mute, unmute, or toggle (default) the default input microphone via IPC. |
| `kanso-volume status [--json]` | Report daemon reachability, visibility, master volume/mute, outputs, default mic state, and active app count. |
| `kanso-volume quit` | Gracefully stop the running daemon. |
| `kanso-volume check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates paths, theme mode, sound/routing preferences, and taskbar anchor geometry. |
| `kanso-volume list [--json]` | Inspect active audio state (`master`, `outputs`, `default_mic`, `apps`) from running daemon if available, or headless summary. |
| `kanso-volume --dry-run` | Headless summary of resolved paths, preferences, and anchor geometry without opening a window. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Do not bloat the quick popover with hardware card profiles, mic gain sliders, or per-app stream-to-sink routing matrices; keep full native Sound Settings (`kanso-settings --page sound`) one click away.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-volume`.
* Run the isolated graphical GTK tests (`make test-ui-apps` or headless Cage under `scripts/run-isolated-session.py`): growing/shrinking mixer rows + drag echo guard, output drawer keyboard navigation + zero key leakage + Escape/Enter + top-edge downward flip, single-output read-only header vs multi-output button + focus recovery, shared `Action::Quiet`/`Action::Destructive` mute states + dynamic tooltips/accessible names, per-app slider wheel-scroll immunity, master slider wheel-scroll adjustment (`±5%` steps, over-amplification cap, and drawer/drag/disconnected guards), disconnected audio server state retention, and reduced-motion immediate snapping.
* Headless CLI checks (`kanso-volume check`, `kanso-volume --dry-run`, `kanso-volume list --json`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Live Wayfire verification: daemon attaches flush to `sfwbar`, per-app sliders scroll smoothly without changing values, Master volume stays pinned at bottom, and changes sync live with taskbar scroll (±5%) and middle-click mute.
