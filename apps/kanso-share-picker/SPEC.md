# `kanso-share-picker` — Native Screen & Window Share Picker for Kanso OS

* **Status:** `v1` *(Native `xdg-desktop-portal-wlr` chooser with live monitor & window previews, multi-monitor arrangement diagram, and Kanso Acrylic Dark/Light UI)*
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` + C Wayland capture bridge (`ext-foreign-toplevel-list-v1`, `ext-image-capture-source-v1`, `ext-image-copy-capture-v1`, `xdg-output-unstable-v1`) — zero GNOME, libadwaita, Qt, or KDE runtime dependencies
* **Architecture:** Pure headless library (`kanso-share-picker-core`) + thin on-demand `Layer::Overlay` GTK3 binary (`kanso-share-picker`)

---

## 1. Goals

1. **Drop-In `xdg-desktop-portal-wlr` (`dmenu`) Chooser:**
   * Configured via `/etc/xdg/xdg-desktop-portal-wlr/config` (and `/etc/skel/.config/xdg-desktop-portal-wlr/config`) with `chooser_type=dmenu` and `chooser_cmd=kanso-share-picker`.
   * Reads the newline-separated source list from `stdin` (`Monitor: <name> <description>` and/or `Window: <title> (<identifier>)`), presents the native Kanso Acrylic picker, writes the **exact verbatim chosen line** to `stdout` and exits `0` on confirmation, or prints nothing and exits `1` (never `127`) on cancellation.
   * Respects the requesting application's `source_type` filter automatically:
     * Monitors only (e.g., Discord **Share entire screen**) → opens directly in **Share a Screen** mode.
     * Windows only (e.g., Discord **Share a window**) → opens directly in **Share a Window** mode.
     * Both monitors and windows (e.g., OBS, Firefox, Chromium) → opens **Choose What to Share** with a segmented **Screens / Windows** tab bar.
2. **First-Class Multi-Monitor Selection:**
   * Enriches every `Monitor:` entry with live `wl_output` v4 + `zxdg_output_v1` metadata (logical position, physical resolution, refresh rate, scale) and live desktop preview thumbnails via `ext-output-image-capture-source-manager-v1` + `ext-image-copy-capture-manager-v1`.
   * Sorts monitors deterministically by logical `(x, y)` coordinates (`Display 1`, `Display 2`, …).
   * When 2+ monitors are present, displays an interactive miniature **Display Arrangement Map** synchronized with the live monitor preview cards so users can immediately distinguish displays by spatial position, live preview, connector (`HDMI-A-2`, `DP-1`), and resolution/refresh rate.
3. **Live Window Previews & Exact 1:1 Toplevel Matching:**
   * Matches every `Window: <title> (<identifier>)` entry directly by its unique `ext_foreign_toplevel_list_v1` identifier — guaranteeing exact 1:1 pairing even when multiple windows share identical titles or `app_id`s.
   * Captures live downscaled window previews via `ext-foreign-toplevel-image-capture-source-manager-v1` + `ext-image-copy-capture-manager-v1` and resolves XDG `.desktop` icons and friendly app names.
   * Zero background daemon and zero idle overhead: capture sessions run only for visible cards on the active tab and are torn down immediately on tab switch or dialog close.
4. **Transient Layer-Shell Overlay & Unified Kanso Acrylic Design System:**
   * Runs as a centered `gtk-layer-shell` `Layer::Overlay` surface paired with a fullscreen transparent click-outside backdrop so it never appears in the `sfwbar` taskbar or `Alt+Tab` switcher and dismisses automatically on click-outside or focus change.
   * Renders a close-only 36 px Kanso header inside a floating acrylic frame. Repaint previews and the arrangement map when the shared palette changes, keeping the current selection.
   * Locks outer width and body viewport height once per session across a homogeneous crossfade `Gtk::Stack` (`PickerSessionLayout`) so switching between **Screens** and **Windows** tabs or filtering windows never resizes the dialog, with balanced layouts across single-monitor, multi-monitor, and small or large window lists.
   * Ships a hidden `NoDisplay=true` `kanso-share-picker.desktop` (`Icon=video-display-symbolic`) so any desktop fallback resolves a native Kanso icon.
   * Supports instant keyboard navigation (`Arrow` keys, `Home`/`End`, `Tab`, `Enter`, `Escape`, `Ctrl+F` search), single-click select, and double-click immediate share.
5. **Decoupled Headless Core & Verification:**
   * All `xdpw` stdin/stdout parsing, `.desktop` icon/name indexing, multi-monitor arrangement normalization & hit-testing, responsive grid layout math, and search/selection state transitions live in `kanso-share-picker-core` with zero GTK/Wayland linkage.

---

## 2. Non-Goals

* Not a persistent resident daemon (launched on demand by `xdg-desktop-portal-wlr` and exits immediately after selection or cancel).
* Not a replacement for `xdg-desktop-portal-wlr`'s PipeWire streaming pipeline itself.
* No GNOME (`libadwaita`, `gtk4`), KDE, Qt, or external dmenu/rofi/wofi/fuzzel dependencies.

---

## 3. CLI Interface

| Command | Behavior |
|---|---|
| `kanso-share-picker` | Standard `xdg-desktop-portal-wlr` (`chooser_type=dmenu`) mode: reads candidate lines from `stdin`, opens GTK3 picker, prints exact selected line to `stdout` (exit `0`) or prints nothing on cancel (exit `1`). |
| `kanso-share-picker --check` | Headless self-check (no display required): validates XDG paths, theme tokens, `.desktop` index, and `xdpw` protocol parsing/roundtrip. |
| `kanso-share-picker --dry-run [--sample] [--select-index N]` | Headless verification mode: parses `stdin` (or a realistic multi-monitor + multi-window sample with `--sample`), computes layout & arrangement geometry, and prints diagnostic output (or echoes item `N` verbatim when `--select-index` is set). |
| `kanso-share-picker --demo` | Live interactive preview mode: queries active Wayfire monitors and windows directly via Wayland and opens the picker UI without requiring `stdin`. |

---

## 4. Acceptance Tests

1. `cargo test --workspace` passes all headless unit tests in `kanso-share-picker-core`:
   * `Monitor:` and `Window:` parsing including titles containing nested parentheses, empty titles, redundant trailing `(connector)` descriptions, and verbatim `raw_line` preservation.
   * Multi-monitor left-to-right sorting, negative/offset coordinate normalization, and mini-map hit testing.
   * Responsive grid layout computation for single monitor, dual/triple monitors, and large window lists.
   * Search filtering, tab switching, and 2D keyboard grid navigation.
   * `.desktop` icon and friendly app display-name resolution.
2. `kanso-share-picker --check` succeeds cleanly with `WAYLAND_DISPLAY` and `DISPLAY` unset.
3. `kanso-share-picker --dry-run --sample --select-index 0` prints the exact verbatim source line to `stdout` and exits `0`.
4. `cargo fmt --check`, `cargo clippy -- -D warnings`, `python3 scripts/lint.py`, and `bash scripts/check-pkg-deps.sh` all pass cleanly.
5. On live Kanso OS, clicking **Share a window → Make Selection** and **Share entire screen → Make Selection** in Discord invokes `kanso-share-picker` through `xdg-desktop-portal-wlr` with zero `command not found` or `no output found` errors.

### Dialog controls

Use [kanso-ui](../kanso-ui/SPEC.md) for search, actions, keyboard cues
and scrollbar gestures. Reserve room for the scrollbar beside each fixed preview
grid so tab switches and filtering preserve card widths. Draw the monitor map and previews using current palette values,
with opaque badges over captured pixels. Run
`shared_search_filters_sources_and_guards_share` in an isolated GTK session
to verify that an empty result disables Share and clearing the filter
restores the original source line.
