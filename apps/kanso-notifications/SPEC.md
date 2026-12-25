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
   * Sticky single-row header (**Notifications** + unread count pill, shared compact `kanso_ui::Toggle` **Mute** latched keycap inside an intruded well keeping header width stable with dynamic tooltip and accessible name, quiet **Clear All** switching to destructive when archiving is disabled), fixed-width layout invariant across empty, muted, and populated states (only height adapts, anchored atomically to the taskbar edge/half so upward/inward growth has zero 1-frame jump), symmetric 3-zone layout with a persistent transparent bottom footer (right-aligned **Archived** in Active view matching the exact position of **← Notifications** alongside `"Archive gets cleared on log out"` in Archive view, with zero redundant divider rules), shared `.ku-notice` inhibitor and inline 4-second **Undo** banners, clear hover highlight on all notification cards, subtle accent unread dot for newly arrived items vs **Earlier** tag for restored items, Fluent `pan-down-symbolic`/`pan-up-symbolic` group chevrons, shared focusable group toggle buttons, ellipsized action pills, live 30-second relative timestamp refresh while open, hand pointer cursors on all buttons and clickable cards/toasts, crisp opaque in-window `GtkOverlay` pass-through hover tooltips (RTL-aware and clamped inside the frame so no Center or Toast tooltip ever clips behind `sfwbar`), shared leading keyboard focus marks (`ui::focus::side_mark`) gated on keyboard focus visibility, reading-order `Tab`/`Shift+Tab` traversal across Header → Inhibitor → Feed (one stop per list) → Undo → Footer, in-feed keyboard navigation (`Up`/`Down`/`j`/`k`/`Home`/`End`/`Page_Up`/`Page_Down` with auto-scroll, `Left`/`Right` group expand/collapse mirrored in RTL, `Enter`/`Space` activating focused buttons or feed items, `Delete`/`Backspace`, `a` for Archive view, `Ctrl+Z`, `d`, `Ctrl+Shift+C`), full nested `Escape` hierarchy (clear non-empty inline reply → blur empty reply to card → collapse expanded group & focus header → return from Archive to Active → hide Center) with focus recovery when controls disappear or disable, blank-reply `Send` gating, and immediate snap when `gtk-enable-animations` is disabled.
3. **History Limits, Cross-Session Persistence & In-Memory Session Archive:**
   * **Per-App & Global Active Caps + 72h TTL:** Defaults to `max_per_app_history = 20` (`5..=50`), `max_total_history = 150` (`50..=500`, keeping `max_history` as a backward-compatible config alias), and `retention_hours = 72` (3-day TTL; `0` disables TTL). Per-app cap overflow rolls the oldest item of that app into the Session Archive so no noisy app starves quieter apps; 72h TTL expiry prunes directly.
   * **Active-Only Disk Persistence:** Undismissed non-transient Active notifications persist atomically (`0600` temp-file + rename, 250ms debounce + synchronous flush on `SIGTERM`/`SIGINT`/`quit`) to `~/.local/state/kanso/notifications-history.json`, with raw `image-data` contact avatars cached as auto-pruned `44×44` PNG thumbnails in `~/.local/state/kanso/notification-thumbs/<id>.png` (live notifications display a bounded `≤512px` aspect-preserving `<id>-preview.png` so wide previews and HiDPI avatars keep their detail; both files share the same `0600` mode and cleanup). Restored items silently hydrate into Active Center on login (never re-popping as floating toasts), strip stale D-Bus actions/inline-reply, preserve clickable `<a href="...">` links, and launch/focus their owning `.desktop` app via `gtk-launch` + `xdg-activation-v1` on left-click.
   * **In-Memory Session Archive (Cleared on Logout):** Bounded in-memory ring buffer (`max_archive = 100`, `10..=500`, never written to disk, never increments taskbar unread badge). Captures user-dismissed Active notifications, Clear Group / Clear All batches, per-app cap rollovers, and `transient` notifications (on expiry, toast `✕`, or when suppressed by DND/Center open). App-initiated `CloseNotification(id)` deletes directly from Active Center without archiving.
   * **Archive View & Undo:** Dedicated **Archive** sub-view opened from the bottom-right **Archived** footer (calm header with `Back` button, title and count pill; per-card **Restore** (`edit-undo-symbolic`) and permanent **Delete** (`window-close-symbolic`); unified bottom footer pairing `"Archive gets cleared on log out"` above bottom-left destructive **Delete All**—kept clear of card Restore buttons—opposite the bottom-right **Notifications** return button), inline 4-second **Undo** bar + `Ctrl+Z` single-level undo for the last dismissed item or Clear Group/All batch, and automatic reset to Active view whenever the Center is reopened.
4. **Floating Toast Overlay (`Layer::Overlay`):**
   * Anchored by default to the **bottom-right** corner (automatically clearing `sfwbar`'s exclusive zone on all 4 taskbar edges; configurable in `~/.config/kanso/notifications.json`), with newest toasts nearest the taskbar pushing older toasts gently upward via smooth reveal animations.
   * Stack cap (default `3`) with clickable `"+N more in Notifications"` overflow chip when more arrive.
   * **Hover-to-Pause:** Hovering over any toast pauses its auto-dismiss countdown and resets it to the full duration on leave.
   * **Unified Pointer & Dismissal Semantics:**
     * Auto-timeout or clicking `✕` on a floating toast → keeps non-transient notifications in **Active Center** (never archiving them); moves `transient` notifications into **Session Archive** first.
     * Left-click card body → invoke default action (minting a real `xdg-activation-v1` token for click-to-focus) and keep non-transient notifications in **Active Center** (never sending them to Archive; hides floating toast if clicked from toast); for restored persisted cards in Active Center, launches/focuses the owning `.desktop` app.
     * **Right-click AND Middle-click (unified):** Perform the exact same **Archive** action across both floating toasts and Active Center cards/groups (and emit `NotificationClosed(Dismissed)` for live items). Inside the Session Archive view itself, Right-click and Middle-click are safe no-ops so permanent deletion always requires explicit `✕` or **Delete All**.
   * **Inline Reply on Toasts:** Clicking a reply input switches the toast window's `gtk-layer-shell` keyboard mode to `ON_DEMAND` (and pauses expiry) without stealing focus on arrival; submitting emits `NotificationReplied(id, text)` and restores `KeyboardMode::None`.
5. **Fullscreen and Screen-Share Popup Inhibitors:**
   * The [shared Wayfire watcher](../kanso-wayfire-ipc/SPEC.md) detects only the focused, mapped, unminimized fullscreen toplevel and automatically pauses non-critical popups while fullscreen (routing them quietly into the Center and updating the taskbar indicator), and tracks the currently focused output for multi-monitor toast placement.
   * The Mute switch always reflects manual DND alone. Minimize, switch away or leave fullscreen to show unread non-transient alerts from the last 15 seconds (up to the visible toast limit) with fresh timers. Opening the Center, enabling manual DND or starting an external popup inhibitor cancels pending alerts.
   * On connection loss the last fullscreen inhibitor stays in effect until a replacement snapshot arrives. Each subscription must be acknowledged before reading mapped views and the focused output. The daemon publishes `wayfire_state = ready` only after applying both replies. The GTK thread handles neither handshake nor cursor socket I/O.
   * Reference-counted inhibitor IPC (`kanso-notifications inhibit --id screen-share --reason "Screen sharing"` / `uninhibit --id screen-share`) wired directly to `xdg-desktop-portal-wlr`'s `exec_before` / `exec_after` hooks suppresses popups automatically while screen-sharing, with a one-click **Resume** override inside the Notification Center. The portal service releases all remaining `screen-share` references on exit, including crashes, preserving manual DND and unrelated inhibitors.
6. **Minimal Taskbar Indicator (`sfwbar`):**
   * Atomically publishes live state to `$XDG_RUNTIME_DIR/kanso-notifications-state.json` (plus NDJSON `watch` stream) with zero polling.
   * `sfwbar` displays the clean scalable `kanso-notifications-symbolic` chat icon sized to stand out from regular tray icons, overlays a crisp `@kanso_accent` dot when unread notifications exist, swaps to `kanso-notifications-disabled-symbolic` when DND or an inhibitor is active, shows live unread/DND counts in the tooltip, highlights the pill while the Center is open, and toggles DND on middle-click.
7. **Unified Kanso Acrylic & Extruded Surface Design System:**
   * Inherits `@kanso_*` Dark/Light tokens from `~/.config/kanso/tokens-dark.css` / `tokens-light.css`, dynamic `rem` typography from `~/.config/kanso/typography.css`, and system-wide `.kanso-extruded` / `.seam-*` / `.kanso-extruded-shell` styling from `~/.config/kanso/extruded.css` with zero-restart live reload via `kanso-notifications reload` and inotify file monitors.
   * Publishes its live extruded span to `$XDG_RUNTIME_DIR/kanso-extruded-notifications.json` for `sfwbar`'s seamless taskbar border cutout and smoothly extrudes (`170ms` ease-out cubic) / retracts (`130ms`) perpendicular to the active taskbar seam.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-notifications daemon [--show-on-start]` | Run the resident `org.freedesktop.Notifications` + GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-notifications.sock`. |
| `kanso-notifications toggle [--output <name>]` | Toggle Notification Center visibility (auto-starts daemon if not running). |
| `kanso-notifications show [--output <name>]` | Show Notification Center. |
| `kanso-notifications hide` | Hide Notification Center if visible. |
| `kanso-notifications dnd [on\|off\|toggle\|status]` | Control or query Do Not Disturb mode. |
| `kanso-notifications clear [--app <name>] [--permanent]` | Move all active notifications (or a single app's group) to Session Archive, or permanently delete when `--permanent` is passed. |
| `kanso-notifications dismiss-toasts [--app <name>] [--id <id>] [--on-paste] [--json]` | Dismiss visible floating toast banner(s) (all, for a single app, or a specific notification ID) into Active Center without removing non-transient notifications from history. When `--on-paste` is set, respects `dismiss_screenshot_toast_on_paste` in `~/.config/kanso/notifications.json`. |
| `kanso-notifications archive [list\|restore <id>\|clear] [--json]` | Inspect, restore to Active Center, or permanently wipe the in-memory Session Archive. |
| `kanso-notifications undo` | Undo the most recent archive action (single card or Clear Group / Clear All batch). |
| `kanso-notifications inhibit --id <id> [--reason <text>]` | Acquire a reference-counted popup inhibitor (e.g. `screen-share`). |
| `kanso-notifications uninhibit --id <id> [--all]` | Release a popup inhibitor (or force-release all refs with `--all`). |
| `kanso-notifications clear-inhibitors` | Clear all active manual/external inhibitors. |
| `kanso-notifications reload` | Live-reload config, Acrylic CSS tokens, typography, and taskbar anchor geometry. |
| `kanso-notifications status [--json]` | Report daemon reachability, visibility, unread/total/archive counts, DND, active inhibitors, `wayfire_state` and `focused_output`. |
| `kanso-notifications list [--json]` | Dump active notifications and grouped summary from the running daemon. |
| `kanso-notifications watch [--json]` | Stream event-driven NDJSON state updates until disconnected (zero polling). |
| `kanso-notifications check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates config, paths, theme mode, markup sanitizer, and taskbar/toast anchor geometry. |
| `kanso-notifications --dry-run` | Headless summary of resolved paths, config, and anchor geometry without opening a window. |
| `kanso-notifications test-notify [--kind <kind>]` | Emit sample freedesktop notifications (`basic`, `actions`, `reply`, `progress`, `critical`, `group`, `transient`, `all`) for live QA. |
| `kanso-notifications quit` | Gracefully stop the running daemon. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`, `gtk4`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Do not host media playback (MPRIS) controls or audio sliders inside the Notification Center.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* `python3 scripts/test-wayfire-daemons.py` starts the daemon before the compositor socket appears, changes fullscreen state during synchronization, drops the connection, then verifies a replacement snapshot and subsequent events in an isolated session.
* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-notifications`.
* Headless CLI checks (`kanso-notifications check`, `kanso-notifications --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE/`libadwaita` dependency bleed.
* Live Wayfire verification: daemon owns `org.freedesktop.Notifications`, renders Acrylic toasts (with hover-pause, actions, inline reply, progress bar, `✕`/auto-timeout-to-center, unified right/middle-click archive, transient-to-archive), persists Active notifications across daemon/session restart (`~/.local/state/kanso/notifications-history.json`) without re-popping toasts, keeps Session Archive strictly in-memory with `Restore` and `Ctrl+Z` undo, docks the adaptive Notification Center flush to `sfwbar`, syncs the taskbar bell accent dot & DND icon live, activates clicked apps via `xdg-activation-v1`, and pauses popups during fullscreen / screen-share inhibitors.
* Verify card headers in Dark and Light at 10 and 15 pt. Keep the app name in muted medium body text and the age in muted body text. Ellipsize long names while leaving a recognizable prefix. At 10 pt keep one row even on a 276 px grouped card, shortening the age when needed (e.g. **Earlier · 1d**). At larger text sizes, move the complete **Earlier · Yesterday** label below the name when space runs short. Keep **Urgent**, the icon and controls on the first row. Check that a restored Telegram card at 357 px shows **Earlier · 1h ago** inline and that a time refresh can change the layout in either direction.
* Verify [shared actions](../kanso-ui/SPEC.md), `Toggle` DND state, `.ku-notice` banners, progress and reply controls in both themes. Only the reply field may request keyboard input on a toast, and blank replies keep **Send** disabled. The card keeps its own hover tracking and RTL-safe in-window tooltips. Verify reading-order `Tab`/`Shift+Tab`, nested `Escape`, focus recovery, reduced-motion snap, and that long reply text and action labels fit the narrowest feed at 15 pt.
