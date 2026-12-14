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
   * Publishes its live extruded span to `$XDG_RUNTIME_DIR/kanso-extruded-calendar.json` so `sfwbar` opens a seamless taskbar border cutout across the junction (widening/contracting in sync as the side panel opens or collapses) and smoothly extrudes (`170ms` ease-out cubic) / retracts (`130ms`) perpendicular to the active taskbar seam.
2. **Integrated Transparent-BG Icon Rail & Slide-Over Choreography:**
   * Resting state displays the minimalist Calendar pane alongside an integrated right-edge vertical icon column (`background: transparent` inside the unified acrylic surface) hosting **Plans**, **Timer**, and **Zones** (mirrored to the left edge on left-docked vertical taskbars).
   * Clicking any rail icon keeps the icon rail **stationary** while the Calendar smoothly slides aside (`GtkRevealer`, `SLIDE_LEFT` / `SLIDE_RIGHT`) and the selected panel slides into its vacated slot beside the rail. Clicking the active icon again collapses back to the resting single-pane Calendar.
   * Extensible module architecture: future modules append a rail icon without enlarging the resting calendar footprint.
3. **Calendar Pane (Continuous VSync Cairo Canvas):**
   * Live tabular clock (`HH:MM:SS`) paired with a clickable full-date subtitle (`Jump to today`) and a hairline header divider.
   * Direct split **Month** and **Year** header pills (`[ December ]` `[ 2026 ]`) for 1-click access to the 4×3 Months or 4×3 Years pickers (with smooth scale+crossfade transitions and active plan indicators), animated **Today** quick-jump pill (`GtkRevealer`), and vertical `▲` / `▼` chevrons aligned with vertical scroll direction.
   * VSync-locked Cairo + Pango continuous week-strip canvas (`CalendarCanvas`) with sticky weekday headers, ISO week-number rail, 1-notch-per-month eased vertical glide on mouse wheel (chaining rapid ticks smoothly), 1:1 native-framerate touchpad scrolling with directional magnetic month snap on release, smooth month-prominence crossfading, micro month tags on the `1`st of adjacent months, soft top/bottom edge feathering while moving, subtle cursor spotlight, solid `@kanso_accent` Today pill, selected-day outline, and up to 3 `@kanso_accent` plan indicator dots.
   * Full keyboard navigation (`Left`/`Right`/`Up`/`Down`, `PageUp`/`PageDown`, `Home`/`T` for Today, `Enter` to open Plans, layered `Escape`) and double-click on any date to jump straight into Plans.
   * Interactive footer showing the selected ISO week badge (`W50`), relative day distance (`Today`, `Tomorrow`, `In 5 days`, `3 days ago`), and a clickable Plans quick-action chip (`2 plans ›` / `+ Add plan`).
4. **Plans Panel (Schedule + To-Do + Smart Time Catch):**
   * Displays the selected date's **Schedule** items (accent bar + title + time/range, with hover delete) and checkable **To-Do** items (clickable completion toggle + hover delete), persisted atomically (`0600` temp-file + rename) to `~/.local/state/kanso/calendar-plans.json`.
   * Bottom composer arranged left-to-right: **`[ Time Selector ] [ "17:00 event or task..." ] [ + ]`**.
   * **Time Selector Pill** defaults to `To-do` (submits to To-Do list). Clicking opens an inline popover to toggle `To-do` vs `Scheduled`, tweak exact `HH:MM` (24-hour), and choose an optional duration (`None`, `15m`, `30m`, `45m`, `1h`, `2h`).
   * **Smart 24h Time Catch + Kanso Glare:** Typing a valid 24-hour time (`h:mm` or `hh:mm`, `0:00..23:59`) anywhere in the text field automatically catches it, highlights the time token inline inside the `GtkEntry` using `@kanso_accent`, updates the Time Selector pill to that time (with `@kanso_accent` styling), and triggers Kanso's one-shot diagonal specular glare sweep (`24°`, `740ms`, matching `kanso-settings`'s `glint.rs`). The user can still manually overwrite `HH:MM`, duration, or switch back to `To-do` afterward.
5. **Timer Panel & Editable H/M/S Presets:**
   * Cairo circular progress ring + live tabular countdown (`MM:SS`, switching automatically to `HH:MM:SS` when ≥ 1 hour), quick preset chips, `Start` / `Pause`, and `Reset`.
   * Runs inside the resident daemon even when the flyout is closed, showing a pulsing `@kanso_accent` dot on the Timer rail icon while active and emitting a desktop notification via `notify-send` / `org.freedesktop.Notifications` upon completion.
   * Top-right Settings gear button toggles an inline one-column **Timer Presets** editor where each row has three separate fields (`h`, `m`, `s` with the unit suffix rendered inside each field, defaulting to `00` for newly added rows), a `×` remove button, a bottom `+ Add preset` button, `Defaults`, and `Done`. Presets persist to `~/.config/kanso/calendar.ini`.
6. **Zones Panel (Offline `tzdata` World Clocks):**
   * Clean list of live world clocks (no scrubber) reading POSIX `TZif` files directly from `/usr/share/zoneinfo` (zero external timezone crates, always synchronized with Arch `tzdata` DST rules).
   * Pinned Local clock + removable user cities with `+1d` / `-1d` day-shift indicators.
   * Dashed `+ Add timezone` button directly under the last city opens an inline live search over IANA cities/timezones; clicking adds the city and persists to `~/.config/kanso/calendar.ini`.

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
