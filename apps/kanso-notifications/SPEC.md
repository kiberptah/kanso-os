# `kanso-notifications` — Native Acrylic Notification Daemon & Center for Kanso OS

* **Status:** `v1` *(Replaces `swaync` as the default Kanso OS notification daemon and Notification Center — zero `libadwaita`, GTK4, or KDE runtime dependencies)*
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + GIO `GDBus` (`org.freedesktop.Notifications` v1.2) + `xdg-activation-v1` Wayland bridge
* **Architecture:** Pure headless library (`kanso-notifications-core`) + zero-GTK fast CLI client (`kanso-notifications`) + resident GTK3 / `wlr-layer-shell` daemon (`kanso-notifications-daemon`)

---

## 1. Design Principles & UX Contract (v1)

1. **Full `org.freedesktop.Notifications` v1.2 Spec Coverage:**
   * Implements `Notify`, `CloseNotification`, `GetCapabilities`, `GetServerInformation`, and signals `NotificationClosed`, `ActionInvoked`, `ActivationToken`, and `NotificationReplied`.
   * Advertises `actions`, `action-icons`, `body`, `body-hyperlinks`, `body-markup`, `icon-static`, `persistence`, and `inline-reply`.
   * Handles urgency (`low`, `normal`, `critical`), `replaces_id`, `synchronous` / `x-canonical-private-synchronous`, `transient`, `resident`, `desktop-entry`, `category`, `value` (0–100 progress bar), `image-data`/`icon_data` raw RGBA/RGB buffers, `image-path`, `app_icon`, and safe Pango/HTML markup sanitization with clickable hyperlinks.
   * Deliberately excludes media playback controls (MPRIS) — the Notification Center is strictly for notifications, never ongoing media playback.
2. **Taskbar-Attached Adaptive Acrylic Notification Center:**
   * Anchors flush against `sfwbar` on any screen edge (`bottom`, `top`, `left`, `right`), edge-aligned to the taskbar Notification bell pill via `$XDG_RUNTIME_DIR/kanso-notifications-anchor.json`, with synchronized outer corner rounding and directional 2px inset light bevel.
   * **Adaptive floating card height:** Compact when empty or holding few notifications, expanding smoothly up to ~78% of monitor height before scrolling.
   * Uses a transparent click-outside backdrop (`namespace = "kanso-notifications-backdrop"`) with an exact window cutout in its Wayland input region so clicking outside or pressing `Escape` dismisses cleanly while keeping `sfwbar` clickable.
   * Sticky single-row header (**Notifications** + unread count pill, **Do Not Disturb** pill toggle, **Clear All**), conditional **Auto-Paused** banner during active inhibitors, smart per-app collapsible notification groups (with stacked card visual cue for 2+ notifications from the same app), live relative timestamps, expandable long text, inline reply, action pills, and full keyboard navigation (`Up`/`Down`/`j`/`k`, `Enter`, `Delete`/`Backspace`, `d`, `Ctrl+Shift+C`, `Escape`).
3. **Floating Toast Overlay (`Layer::Overlay`):**
   * Anchored by default to the **bottom-right** corner (automatically clearing `sfwbar`'s exclusive zone on all 4 taskbar edges; configurable in `~/.config/kanso/notifications.json`), with newest toasts nearest the taskbar pushing older toasts gently upward via smooth reveal animations.
   * Stack cap (default `3`) with clickable `"+N more in Notifications"` overflow chip when more arrive.
   * **Hover-to-Pause:** Hovering over any toast pauses its auto-dismiss countdown and resumes with a `2s` grace period on leave.
   * **Toast Dismissal Semantics:**
     * Left-click card body → invoke default action (minting a real `xdg-activation-v1` token for click-to-focus) and dismiss toast (unless `resident`).
     * Click `✕` (or right-click) on a floating toast → **dismiss popup into Notification Center** (keeping non-transient items safely in history).
     * Middle-click on a floating toast (or `✕` inside the Center) → **delete permanently** and emit `NotificationClosed(Dismissed)`.
   * **Inline Reply on Toasts:** Clicking a reply input switches the toast window's `gtk-layer-shell` keyboard mode to `ON_DEMAND` (and pauses expiry) without stealing focus on arrival; submitting emits `NotificationReplied(id, text)` and restores `KeyboardMode::None`.
4. **Fullscreen & Screen-Share Auto-DND (Inhibitors):**
   * Event-driven Wayfire IPC monitor (`window-rules/events/watch`) detects mapped fullscreen toplevel views and automatically pauses non-critical popups while fullscreen (routing them quietly into the Center and updating the taskbar indicator), and tracks the currently focused output for multi-monitor toast placement.
   * Reference-counted inhibitor IPC (`kanso-notifications inhibit --id screen-share --reason "Screen sharing"` / `uninhibit --id screen-share`) wired directly to `xdg-desktop-portal-wlr`'s `exec_before` / `exec_after` hooks suppresses popups automatically while screen-sharing, with a one-click **Resume** override inside the Notification Center.
5. **Minimal Taskbar Indicator (`sfwbar`):**
   * Atomically publishes live state to `$XDG_RUNTIME_DIR/kanso-notifications-state.json` (plus NDJSON `watch` stream) with zero polling.
   * `sfwbar` displays a crisp minimal `@kanso_accent` dot on the bell icon when unread notifications exist, swaps to `notifications-disabled-symbolic` when DND or an inhibitor is active, shows live unread/DND counts in the tooltip, highlights the bell pill while the Center is open, and toggles DND on middle-click.
6. **Unified Kanso Acrylic Design System:**
   * Inherits `@kanso_*` Dark/Light tokens from `~/.config/kanso/tokens-dark.css` / `tokens-light.css` and dynamic `rem` typography from `~/.config/kanso/typography.css` with zero-restart live reload via `kanso-notifications reload` and inotify file monitors.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-notifications daemon [--show-on-start]` | Run the resident `org.freedesktop.Notifications` + GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-notifications.sock`. |
| `kanso-notifications toggle [--output <name>]` | Toggle Notification Center visibility (auto-starts daemon if not running). |
| `kanso-notifications show [--output <name>]` | Show Notification Center. |
| `kanso-notifications hide` | Hide Notification Center if visible. |
| `kanso-notifications dnd [on\|off\|toggle\|status]` | Control or query Do Not Disturb mode. |
| `kanso-notifications clear [--app <name>]` | Clear all notifications or a single app's group. |
| `kanso-notifications inhibit --id <id> [--reason <text>]` | Acquire a reference-counted popup inhibitor (e.g. `screen-share`). |
| `kanso-notifications uninhibit --id <id> [--all]` | Release a popup inhibitor (or force-release all refs with `--all`). |
| `kanso-notifications clear-inhibitors` | Clear all active manual/external inhibitors. |
| `kanso-notifications reload` | Live-reload config, Acrylic CSS tokens, typography, and taskbar anchor geometry. |
| `kanso-notifications status [--json]` | Report daemon reachability, visibility, unread/total counts, DND, and active inhibitors. |
| `kanso-notifications list [--json]` | Dump active notifications and grouped summary from the running daemon. |
| `kanso-notifications watch [--json]` | Stream event-driven NDJSON state updates until disconnected (zero polling). |
| `kanso-notifications check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates config, paths, theme mode, markup sanitizer, and taskbar/toast anchor geometry. |
| `kanso-notifications --dry-run` | Headless summary of resolved paths, config, and anchor geometry without opening a window. |
| `kanso-notifications test-notify [--kind <kind>]` | Emit sample freedesktop notifications (`basic`, `actions`, `reply`, `progress`, `critical`, `group`, `all`) for live QA. |
| `kanso-notifications quit` | Gracefully stop the running daemon. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`, `gtk4`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Do not host media playback (MPRIS) controls or audio sliders inside the Notification Center.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-notifications`.
* Headless CLI checks (`kanso-notifications check`, `kanso-notifications --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE/`libadwaita` dependency bleed.
* Live Wayfire verification: daemon owns `org.freedesktop.Notifications`, renders Acrylic toasts (with hover-pause, actions, inline reply, progress bar, `✕`-to-center, middle-click delete), docks the adaptive Notification Center flush to `sfwbar`, syncs the taskbar bell accent dot & DND icon live, activates clicked apps via `xdg-activation-v1`, and pauses popups during fullscreen / screen-share inhibitors.
