# `kanso-switcher` — Live-Preview Window Switcher for Kanso OS

* **Status:** `MVP` *(Replaces Wayfire's built-in 3D carousel `[switcher]` plugin for `Alt+Tab`)*
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + Wayland `ext-image-copy-capture-v1` (zero GNOME, libadwaita, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-switcher-core`) + fast zero-GTK CLI client (`kanso-switcher`) + resident daemon (`kanso-switcher-daemon`) with a triple-buffered native Wayland `wlr-layer-shell` Cairo/Pango panel (falling back to GTK3 layer windows when Wayland layer-shell is unavailable), live event-driven Wayfire window MRU cache, event-driven IPC wakeup, inotify background config/theme/desktop refresh, cached icon surfaces, persistent Wayfire IPC, sysfs-filtered non-blocking evdev probing, and hot-swappable **Vertical List (default)** and **Classic Horizontal Strip** UI layouts

---

## 1. Design Principles & Architecture

Both layouts list one entry per eligible Wayfire parent tree. A focused dialog contributes its active state and most recent focus time to the root. Independent windows of the same application remain separate. Verify with a nested dialog and a second document in the same application using `kanso-switcher list`.


1. **Dual Switchable Layouts (Vertical List Default, Instantly Revertable to Horizontal Strip):**
   * **Vertical List (`layout_mode = "vertical"`, default):** Displays open windows in a centered, fixed-width Acrylic vertical list ordered by Most-Recently-Used (`last-focus-timestamp` from Wayfire IPC). Each row shows `[resolved XDG/GTK app icon (72×72px, 2× horizontal icon size)] — [live rounded preview (72×72px, matching icon size)] — [left-aligned window title on a locked primary-font baseline]`. Total panel height is capped at `<= 60%` of active monitor vertical resolution; when open windows overflow, top/bottom Up/Down arrow bars with hidden-item counts and gradual edge gradient fades engage smoothly.
   * **Classic Horizontal Strip (`layout_mode = "horizontal"`):** Preserves the original centered horizontal rounded-preview strip with app icons underneath, selected-window caption, side scroll arrows with counts, and left/right edge fade.
   * Switching or reverting between layouts is instant with zero restart or rebuild via `kanso-switcher layout horizontal` / `kanso-switcher layout vertical` (or editing `"layout_mode"` in `~/.config/kanso/switcher.json`).
2. **Resident Daemon + Instant Hold-`Alt` / Release-`Alt` Semantics:**
   * Autostarted hidden by Wayfire (`kanso-switcher daemon`) listening on `$XDG_RUNTIME_DIR/kanso-switcher.sock`.
   * Wayfire remains the **single source of truth for keybindings** (`wayfire.ini` `[command]` binds `<alt> KEY_TAB` → `kanso-switcher next` and `<alt> <shift> KEY_TAB` → `kanso-switcher prev`). When the compositor supports `command/register-binding` `"config-binding"` handover, the daemon claims `switcher_next` and `switcher_prev` directly over Wayfire IPC so every tap (including the opening tap) fires with zero `fork()`/`/bin/sh` overhead while preserving live `wayfire.ini`/`wcm` rebinds and restoring shell fallback automatically on disconnect. On older compositors without config-binding handover, the open switcher activates `zwp_keyboard_shortcuts_inhibit_manager_v1` (when configured bindings use `Tab`) so repeated `Alt+Tab` / `Alt+Shift+Tab` taps arrive directly on `wl_keyboard` without spawning the CLI.
   * Click-outside cancellation and outside wheel scrolling use a zero-SHM native `wlr-layer-shell` backdrop backed by `wp_single_pixel_buffer_v1` and `wp_viewporter` (falling back to a GTK layer window when unavailable), avoiding full-screen SHM allocation on open.
   * On Wayland compositors exposing `zwlr_layer_shell_v1` and `wl_shm`, the switcher renders both Vertical List and Horizontal Strip layouts directly onto a persistent 3-slot triple-buffered `wl_shm` ring via Cairo/Pango (`libxkbcommon` keyboard + `wp_cursor_shape_manager_v1` pointer), bypassing GTK3's `GdkFrameClockIdle` 16.67 ms interval sleep so opening and consecutive rapid taps paint in `< 1 ms` and commit for the very next display VSync (single-frame press-to-pixel latency). Live `@kanso_*` Dark/Light design tokens, typography, and symbolic overflow arrows are resolved from `kanso-ui`'s `LiveStyle` and `gtk::IconTheme`.
   * The Wayfire watcher subscribes to output/workspace/toplevel lifecycle events alongside `plugin-activation-state-changed` to maintain an in-memory MRU `WayfireWindowCache` (`~10 us` lookup on open with zero blocking IPC roundtrip, using live queries while disconnected and refreshing the full cache on first open after a workspace or output layout change. Never apply a workspace offset to geometry already updated by Wayfire).
   * While active on `Layer::Overlay` with `KeyboardMode::Exclusive`, the daemon tracks live `wl_keyboard` depressed keys & release events so releasing `Alt` commits focus immediately—including fast `Alt+Tab` taps where `Alt` was released before `wl_keyboard.enter`.
   * During active drag-and-drop operations (where wlroots' `wl_data_device` grab suppresses `wl_keyboard` events for all Wayland clients), the daemon automatically detects held pointer/touch drag buttons, omits the fullscreen backdrop and applies an empty Wayland input region to the switcher window so Wayfire's live drag grab stays uninterrupted on the underlying windows, and tracks `Alt` release (plus `Escape`/`Enter`/arrow keys and fast-tap drag switches) via transient Linux evdev monitoring—committing and raising the target window the instant `Alt` is released while the user keeps holding the mouse button to drop.
   * Also supports interactive non-hold activation (`kanso-switcher show`), arrow keys (`Left`/`Right`/`Up`/`Down`/`Home`/`End`), `Tab`/`Shift+Tab`, `Enter`/`Space` to confirm, `Escape` / right-click / click-outside to cancel, mutual cancellation with Wayfire's `scale` (`Super+Tab` / `Super+Shift+Tab`) and `expo` (`Super+Esc`) overviews (switching directly from `Alt+Tab` to `Super+Tab`/`Super+Esc` even while holding `Alt`, hiding immediately when `scale`/`expo` activate via Wayfire IPC `plugin-activation-state-changed`, and cancelling active `scale`/`expo` before opening), scrolling inside the switcher window to scroll the list/strip viewport when a scrollbar is active, scrolling outside the switcher window (or inside when all windows fit with no scrollbar) to step the active selection by 1 entry per notch (like `Tab`/`Shift+Tab`), left-click on a window item to switch immediately, and middle-click on a window item (in both vertical and horizontal layouts) to close that window while instantly switching the selection highlight to the next window and smoothly collapsing (unscaled) and fading out the closed item as the switcher panel resizes.
3. **Zero-Idle-Overhead Live Previews via `ext-image-copy-capture-v1`:**
   * Connects to Kanso OS Wayfire's `ext-foreign-toplevel-list-v1`, `ext-foreign-toplevel-image-capture-source-v1`, and `ext-image-copy-capture-v1` globals on GTK's shared `wl_display`.
   * Caches the most recent downscaled thumbnail per toplevel identifier for instant zero-blank re-opening and tears down all active capture sessions the instant the switcher hides (zero idle CPU/GPU load).
4. **Unified Kanso Acrylic Design System:**
   * Inherits `@kanso_*` Dark/Light design tokens directly from `~/.config/kanso/tokens.css` (`tokens-dark.css` / `tokens-light.css`) and reloads live when `kanso-theme-toggle` invokes `kanso-switcher reload`.
   * Targets Wayfire Acrylic Kawase blur (`app_id is "kanso-switcher"`) and excludes `pixdecor` server-side decorations.
5. **Decoupled Headless Core:**
   * Configuration, path discovery, Wayfire IPC serialization/filtering/MRU sorting, switcher state machine, horizontal layout math, `.desktop` icon resolution, and daemon IPC live in `kanso-switcher-core` with zero GTK or Wayland linkage and full headless unit-test coverage.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-switcher daemon [--show-on-start]` | Run the resident hidden GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-switcher.sock`. |
| `kanso-switcher next [--all-workspaces]` | Open switcher (hold-`Alt` mode) selecting the next MRU window, or advance selection if already open. Auto-starts daemon if needed. |
| `kanso-switcher prev [--all-workspaces]` | Open switcher (hold-`Alt` mode) selecting the previous MRU window, or move selection backward if already open. Auto-starts daemon if needed. |
| `kanso-switcher show [--all-workspaces]` | Open switcher in interactive mode (stays open until `Enter`, click, or `Escape`). |
| `kanso-switcher hide` | Cancel and hide the switcher if visible. |
| `kanso-switcher reload` | Reload config, Kanso Acrylic CSS tokens, GTK icon theme, and `.desktop` icon index in the running daemon. |
| `kanso-switcher layout [vertical\|horizontal\|toggle]` | Show or switch the active switcher layout (`vertical` or `horizontal`) and live-reload the running daemon. |
| `kanso-switcher status [--json]` | Report daemon reachability, visibility, active layout mode, and tracked window count. |
| `kanso-switcher quit` | Gracefully stop the running daemon. |
| `kanso-switcher check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates config, paths, icon index, and layout geometry. |
| `kanso-switcher list [--all-workspaces] [--json]` | **Headless inspection mode**: dumps switchable windows in MRU order (if Wayfire IPC is reachable) or reports offline cleanly. |
| `kanso-switcher --dry-run` | Headless summary of resolved paths, configuration, and layout metrics without opening a window. |

---

## 3. Configuration (`~/.config/kanso/switcher.json`)

Optional JSON file (`schema_version = 1`; clean defaults apply when absent):

* `layout_mode` (`"vertical"` default | `"horizontal"`): Selects the active UI layout backend.
* `vertical_width_px` (default `560`): Fixed outer width of the vertical list switcher panel.
* `vertical_icon_size_px` (default `72`): App icon and matching square preview size (`72×72px`, 2× horizontal `icon_size_px`) in vertical list rows.
* `vertical_row_spacing_px` (default `6`): Vertical gap between rows in vertical list mode.
* `vertical_max_height_ratio` (default `0.60`): Maximum fraction of active monitor height (`<= 60%`) before vertical scrolling, top/bottom Up/Down arrow+count bars, and top/bottom edge fade engage.
* `preview_width_px` (default `248`): Maximum preview width per card (horizontal mode).
* `preview_height_px` (default `148`): Uniform preview height across the horizontal row.
* `preview_corner_radius_px` (default `10`): Rounded corner radius for every window preview.
* `icon_size_px` (default `36`): App icon size centered underneath each preview (horizontal mode).
* `card_spacing_px` (default `14`): Horizontal gap between cards.
* `max_visible_width_ratio` (default `0.80`): Maximum fraction of monitor width before horizontal scrolling, gradual edge fade-out, and left/right overflow arrow+count indicators engage.
* `workspace_filter` (`"current"` default | `"all"`): Show windows from the active workspace or all workspaces.
* `include_minimized` (default `true`): Include minimized windows (unminimized automatically on commit).
* `show_selected_title` (default `true`): Display a subtle centered title caption for the currently selected window beneath the row.
* `capture_fps` (default `12`): Maximum refresh rate per preview. The switcher spaces out full-window captures and defers both cached refreshes and uncached initial captures until navigation pauses for 120 ms (bounded at 240 ms for missing previews) so GPU readbacks never stall rapid `Alt+Tab` bursts.

---

## 4. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Never steal global keybindings outside `wayfire.ini` (Wayfire remains the single source of truth so all shortcuts stay inspectable in `wcm`).
* Never keep capture sessions running while the switcher is hidden.

---

## 5. Automated Acceptance Contract

* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).
* Reuse the [Wayfire request transport](../kanso-wayfire-ipc/SPEC.md). After a dropped connection, retry a lookup or explicit focus request once. An unconfirmed close or overview toggle must never be replayed. The next action opens a fresh connection. An alternate home may only use its own runtime directory.
* Subscribe to Wayfire `plugin-activation-state-changed` via [kanso-wayfire-ipc](../kanso-wayfire-ipc/SPEC.md) (reporting `wayfire_state` in `status` for `kanso-doctor`) so activating `scale` (`Super+Tab`) or `expo` (`Super+Esc`) cancels the switcher immediately and opening the switcher cancels any active overview plugin.

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-switcher`.
* Headless CLI checks (`kanso-switcher check`, `kanso-switcher check --json`, `kanso-switcher --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Live Wayfire verification: daemon starts cleanly, `Alt+Tab` / `Alt+Shift+Tab` display all open windows in a horizontal row of rounded-corner live previews with app icons underneath, releasing `Alt` focuses (and unminimizes if needed) the selected window, and `kanso-theme-toggle` reloads Dark/Light styling cleanly.
* With GTK animations enabled, initial selection, consecutive Tab and Shift+Tab presses, and overflow indicator state changes must snap immediately without 120 ms transitions locking Wayland's frame callback in either layout. Pointer hover retains the normal 120 ms fade.
* Warm symbolic overflow nav icons and font rasterization at daemon startup alongside idle app icon caching. On opening, request fresh output and window data together and pre-apply layout scroll offsets before mapping. Do not delay selection or Alt release to replay intermediate steps.
* Run `scripts/run-isolated-session.py -- python3 scripts/tests/test_switcher_previews.py BIN_DIR` with both binaries in `BIN_DIR`. In both layouts send three Tab presses 40 ms apart while holding Alt, starting with the switcher hidden and without waiting for intermediate replies. Verify the third target receives focus on release, verify `Alt+Shift+Tab` reverse, click-outside backdrop cancel restoring previous focus, and inside-panel click activation, and verify that rapid Alt+Tab steps wrap without recapturing cached previews, live frames resume on pause and hiding cancels queued work.
* Test [shared overflow buttons and scrollbar dragging](../kanso-ui/SPEC.md) in both layouts. Buttons hide when their count reaches zero without changing the panel size. The vertical thumb stays centered between the fixed-width list and its outer border.
