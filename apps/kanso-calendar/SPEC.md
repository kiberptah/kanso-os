# `kanso-calendar` — Taskbar-Attached Acrylic Calendar, Plans, Timer & Zones for Kanso OS

* **Status:** `v1` *(Replaces `sfwbar`'s built-in `cal.widget` popup — zero GNOME, `libadwaita`, GTK4, Qt, or KDE runtime dependencies)*
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + system `tzdata` (`/usr/share/zoneinfo`)
* **Architecture:** Pure headless library (`kanso-calendar-core`) + zero-GTK fast CLI client (`kanso-calendar`) + resident hidden GTK3 / `wlr-layer-shell` daemon (`kanso-calendar-daemon`)

---

## 1. Design Principles & UX Contract (v1)

1. **Taskbar-Attached Unified Acrylic Flyout via `wlr-layer-shell`:**
   * Anchors via `gtk-layer-shell` (`namespace = "kanso-extruded-calendar"`, `exclusive_zone = 0`) flush against `sfwbar`'s reserved exclusive zone aligned to the taskbar clock pill via `$XDG_RUNTIME_DIR/kanso-calendar-anchor.json` on all four screen edges (`bottom`, `top`, `left`, `right`).
   * Uses a transparent click-outside backdrop (`namespace = "kanso-calendar-backdrop"`) with an exact window cutout in its Wayland input region so clicking outside or pressing `Escape` dismisses cleanly while keeping `sfwbar` clickable.
   * Inherits `@kanso_*` Dark/Light design tokens from `~/.config/kanso/tokens.css`, dynamic `rem` typography from `~/.config/kanso/typography.css`, and system-wide `.kanso-extruded` / `.kanso-extruded-bevel` / `.seam-*` / `.kanso-extruded-shell` styling from `~/.config/kanso/extruded.css` with zero-restart live reload (`kanso-calendar reload` and `inotify` monitors).
   * Publishes its live extruded span to `$XDG_RUNTIME_DIR/kanso-extruded-calendar.json` so `sfwbar` opens a seamless taskbar border cutout across the junction (widening/contracting in sync as the side panel opens or collapses) and smoothly extrudes (`170ms` ease-out cubic) / retracts (`130ms`) perpendicular to the active taskbar seam (snapping immediately when `gtk-enable-animations` is disabled).
2. **Adaptive Screen-Edge Rail & Slide-Over Choreography:**
   * Resting state displays the Calendar pane paired with an integrated transparent-background rail for **Plans**, **Timer**, and **Zones** positioned along a screen edge **perpendicular** to the taskbar so buttons never crowd against a vertical taskbar:
     * **Horizontal taskbars (`bottom` / `top`):** Vertical icon rail (`52px`) along the right screen edge (mirrored to the left screen edge when left-anchored), hosting shared `kanso-ui` quiet icon `ToggleButton`s (`36×36`).
     * **Vertical taskbars (`right` / `left`):** Horizontal homogeneous compact button bar (`Plans`, `Timer`, `Zones` with icons and readable labels) along the bottom screen edge (or top screen edge when top-anchored). Selecting a sub-widget keeps the selector bar stationary, places **Plans / Timer / Zones** directly above (or below) the selector where the Calendar rested with a VSync-locked `220ms` smoothstep fade-in on first reveal (snapping cleanly when animations are disabled, while subsequent switches crossfade via `GtkStack`), and smoothly slides the Calendar aside into open desktop space while locking vertical window height identically across collapsed and expanded states via a shared vertical `GtkSizeGroup` so toggling sub-widgets never shrinks or shifts the flyout vertically. Closing the sub-widget fades the menu out smoothly (`190ms`) as the Calendar retracts and gently fades the Calendar back into place (`130ms` ease-out).
   * Clicking the active toggle again or pressing `Escape` collapses back to the resting Calendar and restores focus to the rail toggle.
   * Extensible module architecture: future modules append a rail toggle without cluttering the calendar grid.
3. **Calendar Pane (First-Principles Sculptural Circular VSync Canvas):**
   * Editorial header stack: live tabular clock (`HH:MM:SS`) directly above a left-aligned clickable full-date button (`Jump to today`), with an animated compact secondary **Today** quick-jump button (`GtkRevealer`) cleanly anchored top-right so it never crowds navigation.
   * Prominent split **Month** and **Year** compact quiet toggle buttons (`.kanso-subtitle`) for 1-click access to borderless 4×3 Months or 4×3 Years pickers (with smooth scale+crossfade transitions and active plan indicators), paired with vertical `▲` / `▼` chevrons.
   * VSync-locked Cairo + Pango continuous week-strip canvas (`CalendarCanvas`, `264px` height, `340px` pane) with borderless sticky weekday headers (`@kanso_accent_text` for today's weekday), quiet ISO week-number column, **1-week-row (1-line) vertical scroll step per mouse-wheel detent** (chaining rapid ticks smoothly while header `▲`/`▼` and `PageUp`/`PageDown` step full months), 1:1 native-framerate touchpad scrolling snapping cleanly to week rows, smooth month-prominence crossfading keeping the dominant month crisp, delicate rounded month-boundary contours separating adjacent months (no cramped micro-tags above day `1`, no multi-cell cursor wireframes), soft top/bottom edge feathering while moving, **pure circular day geometry** (solid `@kanso_accent` disc for Today, translucent `@kanso_active` disc with crisp `@kanso_accent` ring for browsed days, flat `@kanso_hover` circle on hover), short centered `@kanso_focus_ring` keyboard focus mark below the focused cell, and up to 3 `@kanso_accent` plan indicator dots tucked inside the lower arc.
   * Full keyboard navigation (`Tab`/`Shift+Tab` in reading order across all interactive controls, `Left`/`Right` mirrored in RTL, `Up`/`Down`, `PageUp`/`PageDown`, `Home`/`T` for Today, `Enter` to open Plans when the calendar grid holds focus, and layered `Escape` dismissing inner overlays/queries before panels and the flyout) and double-click on any date to jump straight into Plans.
   * Interactive footer showing the selected ISO week badge (`W51`), relative day distance (`Today`, `Tomorrow`, `In 5 days`, `3 days ago`), and a clickable Plans count button (`2 plans ›`) only when the selected day has active plans (no redundant `+ Add plan` button).
4. **Plans Panel (Schedule + To-Do + Auto-Focus + Scrollable Time/Duration Popover):**
   * Displays the selected date's **Schedule** items (accent bar + title + monospace time/range, with focusable compact delete action) and checkable **To-Do** items (shared extruded checkbox + focusable compact delete action) under `kanso_ui::category::group` section headings, persisted atomically (`0600` temp-file + rename) to `~/.local/state/kanso/calendar-plans.json`.
   * Opening Plans automatically focuses the bottom composer input (`[ Time Selector ] [ "17:00 event or task..." ] [ + ]`) so typing can start immediately.
   * **Inline Time & Duration Popover:** Clicking the Time Selector pill opens an inline elevated `.ku-panel` popover featuring shared `kanso_ui::Segmented` (`To-do` | `Scheduled`) tabs above a single compact row of immediately ready `HH:MM` and `Duration` (`m`) inputs (both typeable and scroll-wheel adjustable). In `To-do` mode, `HH` and `MM` remain empty with live greyed-out current local time placeholders; switching to `Scheduled` (or setting a duration from `To-do`) populates the nearest next full hour (`next_full_hour`), typing or scrolling a time switches cleanly to `Scheduled`, clicking `To-do` clears back to placeholders, and clicking anywhere outside the popover dismisses it immediately.
   * **Smart 24h Time Catch + Kanso Glare:** Typing a valid 24-hour time (`h:mm` or `hh:mm`, `0:00..23:59`) anywhere in the text field automatically catches it, highlights the time token inline inside the `GtkEntry` using `@kanso_accent_text`, updates the Time Selector button to that time (with `Action::Primary` styling), syncs the popover tab/fields, and triggers Kanso's one-shot diagonal specular glare sweep (`24°`, `740ms`, `9px` radius, matching `kanso-settings`'s `glint.rs`).
5. **Timer Panel (Always-HMS Ring + Scrollable Dial & Inputs + Horizontal Presets):**
   * Cairo circular progress ring (`148×148`) always displaying zero-padded **`HH:MM:SS`** (e.g. `00:00:07`, `00:05:00`, `01:30:00`), **inline arbitrary `h / m / s` custom duration inputs** directly below the ring (allowing any ad-hoc duration up to `23:59:59` to be set and started without creating a preset, automatically carrying overflow minutes and seconds upward such as `99m` → `01h 39m` and `90s` → `01m 30s`), a **single-row horizontal scrollable presets strip** (horizontal scrollbar underneath only when overflowing, with mouse-wheel horizontal scroll support), stable-width `Start` / `Pause`, and `Reset` (disabled while stopped at full duration).
   * Scroll wheel adjusts hours, minutes, or seconds directly on both the circular dial (with subtle segment hover cue over `HH`, `MM`, `SS`) and the `h / m / s` text fields while stopped or paused, and ignores scroll wheel input while running.
   * Runs inside the resident daemon even when the flyout is closed, showing a `@kanso_accent` dot on the Timer rail button while active (pulsing when animations are enabled, static when disabled) and emitting a desktop notification via `notify-send` / `org.freedesktop.Notifications` upon completion.
   * Top-right compact `kanso_ui::Toggle` gear button toggles an inline one-column **Timer Presets** editor where each row has three separate recessed fields (`h`, `m`, `s` with the unit suffix rendered inside each field, defaulting to `00` for newly added rows), a focusable compact `×` remove button, a bottom compact secondary `+ Add preset` button, `Defaults`, and `Done`. Presets persist to `~/.config/kanso/calendar.ini`.
6. **Zones Panel (Column-Aligned Offline `tzdata` World Clocks):**
   * Clean flat list of live world clocks reading POSIX `TZif` files directly from `/usr/share/zoneinfo` (zero external timezone crates, always synchronized with Arch `tzdata` DST rules).
   * Pinned Local clock + removable user cities aligned in strict vertical columns via shared horizontal `GtkSizeGroup`s: ellipsized city name, centered **UTC/GMT/TZ abbreviation column** separated comfortably from the time column, right-aligned monospace **Time column** whose digits align vertically across all rows, and a dedicated **`+1d` / `-1d` day-shift column** reserved across all rows whenever any city crosses midnight so day shifts never push times out of alignment.
   * Compact secondary `+ Add timezone` button directly under the last city opens an inline elevated `.ku-panel` live search over IANA cities/timezones with a shared `kanso_ui::choice_list()` (`.ku-choices` + leading keyboard side mark) and an inline `"Clear search"` recovery action for empty queries; activating a city adds it and persists to `~/.config/kanso/calendar.ini`.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-calendar daemon [--show-on-start]` | Run the resident hidden GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-calendar.sock`. |
| `kanso-calendar toggle [--output <name>]` | Toggle calendar flyout visibility (auto-starts daemon if not running). |
| `kanso-calendar show [--output <name>] [--panel <plans\|timer\|zones>]` | Show calendar flyout (optionally opening a specific rail panel). |
| `kanso-calendar hide` | Hide calendar flyout if visible. |
| `kanso-calendar reload` | Reload Acrylic CSS tokens, typography, `calendar.ini`, plans, and taskbar anchor geometry. |
| `kanso-calendar status [--json]` | Report daemon reachability, visibility, active panel, timer state, plan count, and configured zones. |
| `kanso-calendar quit` | Gracefully stop the running daemon. |
| `kanso-calendar check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates paths, theme mode, `calendar.ini`, plans store, `tzdata` lookup, smart time parser, and taskbar anchor geometry. |
| `kanso-calendar --dry-run` | Headless summary of resolved paths, config, zones, presets, and anchor geometry without opening a window. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`, `evolution-data-server`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Never embed bulky OAuth2 / CalDAV / cloud account sync engines inside the quick taskbar daemon; keep storage clean, local, and script-friendly JSON/INI.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-calendar`.
* Headless CLI checks (`kanso-calendar check --json`, `kanso-calendar --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Live Wayfire verification: clicking the `sfwbar` taskbar clock toggles the flush-docked Acrylic flyout with seamless border cutout, stationary integrated icon rail slides Calendar left and reveals Plans / Timer / Zones, typing `hh:mm` in Plans catches time with inline accent highlight + glare sweep, Timer presets edit H/M/S in one column, and Zones adds/removes cities from `/usr/share/zoneinfo`.
* Check the [shared controls](../kanso-ui/SPEC.md) in both themes. Toggle a task by its text and checkbox, including text containing markup characters. Check Start, Reset and the preset editor. The calendar canvas, timer ring and separate unit suffixes keep their own drawing and layout.
