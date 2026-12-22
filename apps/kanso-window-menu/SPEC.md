# `kanso-window-menu` — Acrylic Window Header Context Menu for Kanso OS

* **Status:** `MVP`
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + Wayfire IPC — zero GNOME, libadwaita, Qt, or KDE runtime dependencies.
* **Architecture:** Pure headless library (`kanso-window-menu-core`) + zero-GTK fast CLI client (`kanso-window-menu`) + resident hidden GTK3 / `wlr-layer-shell` daemon (`kanso-window-menu-daemon`).

---

## 1. Design Principles & Behavior

1. **Universal Window Header Right-Click Menu (SSD + CSD):**
   * Listens event-driven (zero polling) to Wayfire IPC `view-show-window-menu` events emitted by both:
     * **Server-side decorations (`pixdecor`)** when right-clicking any window's titlebar/header (active or inactive, excluding resize borders and shadows).
     * **Client-side decorations (`xdg_toplevel.show_window_menu`)** for native Wayland CSD apps (GTK3/GTK4 HeaderBar apps, Electron/Chromium CSD, Qt CSD).
   * The [shared Wayfire watcher](../kanso-wayfire-ipc/SPEC.md) retries a missing socket or rejected subscription off the GTK thread. Status reports `wayfire_state` and sets `wayfire_connected` only after acknowledgment. A lost connection dismisses the active menu and discards its target. A fresh request is required to reopen it.
2. **Focused Action Set:**
   * **Maximize** / **Restore** (dynamically reflects the target window's maximized state; disabled for non-resizable or fullscreen windows).
   * **Comfort Size** — resizes and centers the window to Kanso's comfort geometry (`3/4` of workarea height with a `4:3` aspect width capped at `3/4` of workarea width — the exact same sizing maximized windows fall back to on snap-off when their previous size is too large; exits fullscreen/maximized/tiled states cleanly via `wm-actions/set-comfort-size`).
   * **Minimize** — minimizes the target window via `wm-actions/set-minimized`.
   * *(Separator)*
   * **Close** — closes the target window via `window-rules/close-view` with subtle danger hover styling.
3. **Extruded Header Surface & Detached Floating Fallback:**
   * For windows using Kanso's server-side (`pixdecor`) header (detected from `view.base-geometry` vs `view.geometry`), renders as a canonical Kanso extruded surface (`~/.config/kanso/extruded.css`: `.kanso-extruded-shell` + `.kanso-extruded.host-window.seam-top` with optional `.flush-left`/`.flush-right` at screen edges) flush against the exact bottom edge of the header (`y = base_geometry.y`, 0px gap) and horizontally clamped strictly within the header's visible span so the seam never overhangs.
   * For CSD windows (or when there is insufficient room below the header / header is narrower than the menu), automatically falls back to a detached floating Acrylic popover (`.kanso-extruded.floating`) at the cursor position. Reserve the [menu shadow](../../docs/design-system.md#floating-command-menus) outside the clickable frame and remove that space when the menu attaches to a header.
   * Uses a transparent click-outside backdrop (`namespace = "kanso-window-menu-backdrop"`) with an exact cutout around the menu frame, dismissing on outside button press (never on button release, so CSD right-click press events keep the menu open).
   * Supports full keyboard navigation (`Up`, `Down`, `Home`, `End`, `Enter`/`Space`, `Escape`) and auto-dismisses if the target window unmaps.
4. **Unified Kanso Acrylic Design System:**
   * Inherits `@kanso_*` tokens from `~/.config/kanso/tokens.css`, dynamic `rem` typography from `~/.config/kanso/typography.css`, and extruded surface rules from `~/.config/kanso/extruded.css` with live reload via file watchers, `kanso-window-menu reload`, and `kanso-theme-toggle`.

---

## 2. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-window-menu daemon` | Run the resident hidden GTK3/`gtk-layer-shell` daemon listening to Wayfire IPC and `$XDG_RUNTIME_DIR/kanso-window-menu.sock`. |
| `kanso-window-menu hide` | Dismiss the menu if currently visible. |
| `kanso-window-menu reload` | Reload Acrylic CSS tokens and typography in the running daemon. |
| `kanso-window-menu status [--json]` | Report daemon reachability, visibility, Wayfire IPC subscription state, and target view ID. |
| `kanso-window-menu quit` | Gracefully stop the running daemon. |
| `kanso-window-menu check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates paths, theme mode, menu model, placement clamping, and Wayfire IPC discovery. |
| `kanso-window-menu --dry-run` | Headless summary of resolved paths, default menu items, and sample comfort size / placement calculations. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Never steal global keybindings outside `wayfire.ini`.

---

## 4. Automated Acceptance Contract

* `python3 scripts/test-wayfire-daemons.py` checks rejection, delayed startup, target dismissal on disconnect, and fresh show/unmap events after recovery in an isolated session.
* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-window-menu`.
* Headless CLI checks (`kanso-window-menu check`, `kanso-window-menu --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Verify [shared choice rows](../kanso-ui/SPEC.md) in both themes. Keyboard navigation skips disabled actions. Moving the pointer to a row clears the keyboard selection. Close retains its danger cue.
