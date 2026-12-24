# `kanso-launcher` — Taskbar-Attached Windows-Style Launcher for Kanso OS

* **Status:** `MVP` *(Replaces `rofi` as the default Kanso OS application launcher)*
* **Tech Stack:** Rust + GTK3 + `gtk-layer-shell` (zero GNOME, libadwaita, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-launcher-core`) + zero-GTK fast CLI client (`kanso-launcher`) + resident GTK3 / `wlr-layer-shell` daemon (`kanso-launcher-daemon`)

---

## 1. Design Principles & Attachment Model

1. **Taskbar-Attached via `wlr-layer-shell`:**
   * Anchors via `gtk-layer-shell` (`namespace = "kanso-launcher"`, `exclusive_zone = 0`) so Wayfire positions the launcher **flush against `sfwbar`'s reserved exclusive zone** on any configured edge (`bottom`, `top`, `left`, `right`) without hardcoded pixel offsets.
   * Reads `~/.config/sfwbar/sfwbar.config` on open/reload to stay automatically aligned with the user's configured taskbar edge, margin, and layer.
2. **Resident Daemon + Instant Zero-GTK Toggle CLI:**
   * Autostarted hidden by Wayfire (`kanso-launcher daemon`, which `exec`s `kanso-launcher-daemon`) listening on a Unix domain socket at `$XDG_RUNTIME_DIR/kanso-launcher.sock` with event-driven GLib FD wakeup (zero polling timer).
   * Both Wayfire's `<super>` release keybinding (`wayfire.ini`) and `sfwbar`'s Start button invoke the tiny zero-GTK `kanso-launcher toggle` binary (no GTK/Wayland shared libraries loaded on toggle).
   * On cold start, overlap desktop/config indexing and SVG loader warm-up with GTK initialization, populate the visible app-list viewport first and batch-measure labels by font weight (avoiding Cairo/FreeType variable-font thrashing), reserve icon space, and append remaining off-screen rows then pinned/app icons at idle priority. Start and Super must work while off-screen rows and icons fill in. Discard queued work for removed widgets or searches. Retry connection failures only. A lost reply must never replay a toggle.
   * If invoked while no daemon is running, `kanso-launcher toggle` / `show` automatically spawns `kanso-launcher-daemon` detached so launcher activation never fails.
   * The shared `kanso-ipc` guard holds the socket lock for the daemon lifetime. It refuses to displace a live listener and removes only its own socket on shutdown.
3. **Unified Kanso Acrylic & Extruded Surface Design System:**
   * Inherits `@kanso_*` design tokens from `~/.config/kanso/tokens.css`, typography from `~/.config/kanso/typography.css`, and system-wide `.kanso-extruded` / `.kanso-extruded-bevel` / `.seam-*` / `.flush-*` styling from `~/.config/kanso/extruded.css` with live CSS reload on theme changes (`kanso-theme-toggle` / `kanso-settings`).
   * Publishes its live extruded span to `$XDG_RUNTIME_DIR/kanso-extruded-launcher.json` so `sfwbar` opens a seamless taskbar border cutout across the launcher junction, while rendering the opposite-edge 2px inset light bevel on a pass-through `.kanso-extruded-bevel` overlay above child panes.
   * Targets Wayfire Acrylic Kawase blur (`app_id is "kanso-launcher"`) and excludes `pixdecor` server-side window decorations.
4. **Decoupled, Future-Proof Core:**
   * All `.desktop` discovery, category mapping, configuration, layout models, IPC protocol, and provider traits live in `kanso-launcher-core` with zero GTK/Wayland linkage and full headless unit-test coverage.

---

## 2. MVP Scope (v0.1)

* **Top Search Bar + Windows 10–Inspired Three-Band Start Layout:**
  * **Top Search Bar:** Always focused when the launcher opens so the user can type immediately; supports the [search behavior](#launcher-search) below. Use `Up`/`Down` to navigate and `Enter` to activate the highlighted match. Empty search results explain the mismatch inline and provide a **Clear search** recovery action.
  * **Far-Left Utility Rail:** Transparent Windows 10–style vertical rail on the far-left edge with bottom-aligned shared `kanso_ui` icon buttons (`36×36 px`) for **Clipboard history**, **Settings** (`kanso-settings`) and **Power**; activating Power opens a right-anchored Acrylic context menu with **Lock screen** (`kanso-lock`), **Sleep** (`systemctl suspend`), **Log out** (`kanso-session-fade -- pkill -TERM -x wayfire`), **Reboot** (`kanso-session-fade -- systemctl reboot`), and **Shut down** (`kanso-session-fade -- systemctl poweroff`).
  * **Left Column — All Apps List (`A–Z` or Uncollapsed Categories):**
    * Compact header using the shared icon-only `kanso_ui::Segmented` control to switch between **A–Z** and **Categories**. A–Z opens by default with the three most recently added apps, then `#` and the alphabetical sections. Categories keeps every populated category expanded with a symbolic icon, bold name and count.
    * App rows use shared `.ku-choices` styling with `kanso_ui::focus::side_mark` keyboard focus cues and `.kanso-caption.ku-muted` descriptions. Category headers use `kanso_ui::category::heading` and muted pane titles / A–Z dividers use `kanso_ui::category::group`, staying outside app selection and wrapping long category names while preserving counts. The daemon embeds these helpers through `scripts/stage-launcher.sh`. The CLI stays GTK-free.
    * Right-clicking or invoking the context menu (`Menu` / `Shift+F10`) on either grouping segment opens an Acrylic context menu to mark that grouping as the persisted default (`default_grouping` in `launcher.json`).
    * Right-clicking or invoking the context menu (`Menu` / `Shift+F10`) on any app row (in A–Z, Categories, or search results) or pinned tile opens an Acrylic context menu to **Open**, **Restart** (closing all matching windows/processes and relaunching fresh), **Pin/Unpin to Start**, or **Uninstall** (styled with destructive semantics for AppImage/Flatpak entries). Dragging any app row into the Pinned board pins (or repositions) it directly at the dropped grid cell or free coordinates. If the dragged app is already pinned, its existing pinned tile shows as a semi-transparent origin copy at its pinned position while dragging, and returning it back to the All Apps list cancels the drag without unpinning it.
  * **Right Column — Pinned Apps Board (Grid with Skipped Empty Space + Free Placement Mode):**
    * Non-Metro, Kanso Acrylic frosted rounded tiles pre-seeded on first run with installed Kanso OS starter apps (`firefox.desktop`, `thunar.desktop`, `foot.desktop`, `kanso-settings.desktop`).
    * While dragging a pinned tile, a semi-transparent origin copy remains visible at its original position so the user can see where it is being moved from. Dragging a pinned tile back into the left All Apps list highlights the unpin zone with an explicit **Release to unpin** indicator and unpins it on release.
    * Right-clicking (or pressing `Escape`) while dragging either a pinned tile or an All Apps list item cancels the drag immediately without opening a context menu or launching the item.
    * Top shared compact **`Grid`** toggle (`kanso_ui::Toggle`, raised keycap seated in an intruded well matching the grouping switcher) enables/disables grid snapping:
      * **Grid ON *(default)*:** Drag icons anywhere on the grid, freely leaving skipped empty cells between icons, with subtle live grid guides, drop-target preview, and same-size tile swap.
      * **Grid OFF:** Icons can be dragged and placed completely freely at arbitrary pixel coordinates; re-enabling the grid snaps icons to their nearest unoccupied cells without overlapping.
    * **Two Pinned Tile Sizes** (switchable via tile right-click context menu):
      * **Big *(default, 2×2 cells)*:** Twice the small tile size (plus inner gap), crisp larger app icon with left-aligned single-line truncated `.kanso-caption` label underneath.
      * **Small *(1×1 cell)*:** Compact rounded icon-only tile at the current app-list icon size with no label (tooltip shows full name).
* **Fast Launch & Full Keyboard Navigation:**
  * `Up`/`Down` navigate the All Apps list directly from search; `Tab`/`Shift+Tab` traverse all interactive regions with one stop per collection (`Search` → `Grouping` → `All apps` → `Grid` → `Pinned board` → `Clipboard history` → `Settings` → `Power`), skipping the pinned board when empty; `Enter`/`Space` launch the focused app or pinned tile.
  * On the Pinned board, arrow keys / `Home` / `End` browse pinned tiles with a visible keyboard focus mark, `Alt+Arrows` move or swap the focused tile, `Delete` unpins it with automatic focus recovery, and `Menu`/`Shift+F10` opens the tile context menu.
  * `Escape` dismisses the innermost interaction first — closing open menus (restoring focus to their opener), cancelling an active drag, clearing an active search query, and finally hiding the launcher. Clicking outside or pressing `Super` / Start again dismisses cleanly (with focus-out debounce so clicking `#start_btn` never re-opens immediately).
  * All Apps, search, pinned tiles, **Open**, keyboard activation and ordinary launcher IPC use the same window policy. Match mapped, focusable Wayfire toplevels by desktop ID, `StartupWMClass`, application or process identity. Launch normally when no window exists. Restore and focus an existing single-window app (`SingleMainWindow=true`, `X-GNOME-SingleWindow=true`, or Kanso Settings) directly. Keep Settings page shortcuts working through their own command.
  * For other running apps, request a declared `new-window` or `new-empty-window` action when available, otherwise run the normal command once. Check Wayfire off the GTK thread. Prefer a new window, respect a successful handoff, and restore and focus the most recently used matching window after 600 ms if nothing appeared. Verify focus and retry against a fresh snapshot on failure. Opening the launcher again or activating another entry cancels delayed focus. Explicit desktop actions and Restart retain their original commands.
  * **More → Use XWayland** in an app row or pinned tile's context menu toggles a saved preference for that exact desktop ID in `launcher.json` (`xwayland_apps`, empty by default). It takes effect on the next fresh launch, including taskbar requests, desktop actions and Restart. Toggling it leaves running processes alone. Terminal entries, Foot and Flatpak launches retain their own display handling, and still offer **More → Edit…**.
  * For opted-in apps with `DISPLAY` set, remove `WAYLAND_DISPLAY` and `WAYLAND_SOCKET` and select X11 toolkit backends in the child environment. Keep the session environment, original argv, working directory and restart identity intact. If `DISPLAY` is absent, launch normally. This helps dual-backend apps whose Wayland toolkit cannot hide and restore windows. Apps that force Wayland, launches outside Kanso Launcher and existing processes are unaffected. Close, tray actions and save prompts remain under app control.
  * Launches `.desktop` entries as detached processes (honoring `Exec=` field-code expansion, `Path=`, and `Terminal=true` via `foot -e`).
  * A separate systemd user scope inherits session, locale and font settings. GLib reaps each child. Application stderr and failed exits reach the service journal. A launch error or nonzero exit during the first three seconds produces a notification that omits command arguments and raw stderr. Successful handoffs to existing instances stay quiet.
  * Restart verifies executable availability first. Flatpak restarts also check the installed deployment, the document portal via `kanso-doctor --check-portal`, and the running instance IDs, architecture, branch and cgroups. Uncertain identity or portal failure cancels the operation before window closure.
  * Keep window checks and close requests on a single [Wayfire connection](../kanso-wayfire-ipc/SPEC.md) in the restart worker. A rejected or unconfirmed close aborts the restart before signaling processes. Never repeat a close after losing its reply.
  * Restart requests normal window closure first and backs off if windows remain, including save prompts. It signals only verified, unprotected survivors via Linux pidfds, allows time for graceful termination and rechecks identity before escalation. It never removes application locks or restarts the shared portal.
* **Smooth Extrusion Animation:**
  * Smoothly extrudes out of the active taskbar seam (`170 ms`, ease-out cubic) and retracts cleanly back into it (`130 ms`, ease-out cubic) synced to the display frame clock via VSync Cairo clip+translate — never overlapping `sfwbar`, holding the taskbar border cutout open until retraction finishes, supporting smooth mid-flight reversals, releasing keyboard/backdrop input immediately on close, and snapping immediately when GTK animations are disabled (`gtk-enable-animations = false`).
* **Warm UI & Background Live Refresh:**
  * Keeps the GTK3 widget tree, CSS stylesheet, and multi-size decoded `GdkPixbuf` app icons warm in memory across opens (`show()` performs zero disk I/O, zero CSS reparsing, and zero widget reconstruction in the common case, resetting search/grouping state asynchronously after `hide()`).
  * Watches `~/.config/kanso`, `~/.config/sfwbar`, `~/.config/gtk-3.0`, and `.desktop` directories via inotify-backed `gio::FileMonitor` (debounced in the background) plus `kanso-launcher reload`, so newly installed apps, moved taskbars, or theme switches take effect immediately without blocking open latency.

---

## App details and executable shortcuts

Use **More → Edit…** on any app row, search result for an app or pinned tile.
Change the name, description and icon. Enter an icon theme name or choose a
local image. Use the shared desktop file picker. Launched apps inherit
the session’s portal preference. The Kanso
Thunar picker opens in the current icon’s folder and selects
the file, resolving names through the active theme. Choosing the same file
keeps its theme name. When adding or editing an executable shortcut without
a usable icon, open the binary’s folder, including a pending **Locate…**
selection. For desktop entries with a missing image, open its folder when
available. Preview the result before saving. **Reset** loads the desktop
file’s current details into the form. Cancel and Escape discard pending edits.

By default, `app_overrides` in `launcher.json` stores only differences from
the original, by exact ID. The list, search, categories and pins share these
details. The original name remains searchable. Launcher-only changes preserve
launch arguments, including desktop actions and field codes.

**Advanced → Edit desktop file** starts off each time. Explain both scopes
on hover and show the affected path. When enabled, save the unlocalized
`Name`, `Comment` and `Icon` fields in the original application entry. Retain
translations, other groups, actions and permissions. Disable direct editing
for symlinks, protected files and files owned by other users. Never elevate.

In Thunar select one local executable and use **Properties → General → Add
to Launcher…**, **Send To → Add to Launcher…**, or drag it onto Start.
After a 500 ms hover the launcher opens as another drop target. Both drop
targets and both Thunar actions for plain executables open the same review window with the file
path, editable details and Cancel focused.
Require a regular file with execute permission and a UTF-8 path without control
characters. Exclude remote URIs and multiple selections. Recheck
on **Add**. Save a shortcut in `launcher.json` without running, moving or
copying the executable. Pass the original path as
one argument when launched. **More → Remove from Launcher…** confirms removal
of the shortcut, its overrides and pin. The executable stays in place.

Both drop targets also accept regular .desktop and .AppImage files without
execute permission, including mixed-case extensions. Reject symlinks for these
imports. Review a visible desktop application’s name, icon, command and working
directory with Cancel focused. Save only the primary application fields to a
new XDG entry, never actions, handler claims or management IDs. Reject changed
files and duplicate commands. Verify that a Steam URL survives and nothing
runs on Add. Route AppImages to `kanso-appimage add-to-launcher` asynchronously
for name and icon review. Report only completed adds and failures. Exit 3 means the user cancelled. Never index Desktop directly.

For published executable shortcuts, **File types** accepts comma-separated
MIME types. Blank keeps the original launch-only format. A nonempty list
adds `MimeType` and `%F` to the generated entry. Reject malformed types and
URI schemes. Refresh the user desktop database after publication or removal.
File requests validate the shortcut again, preserve the display policy and
append absolute UTF-8 local paths as separate arguments even for running apps.
Never send document requests to desktop actions or private shortcuts.

Thunar can request a review with the current file type prefilled. Reuse the
existing shortcut for the same path and preserve its other types. Require the
requested type, keep Cancel focused and wait for explicit confirmation before
publishing. Verify cancellation, legacy upgrades, literal multi-file arguments
and continued IPC availability throughout review.

For new binaries **Advanced → Create desktop file** starts checked. Clear it
to keep the shortcut private to Launcher. When editing a private shortcut,
creation starts unchecked. Show the destination under the user’s
applications folder. Use the shortcut ID for launch so moves keep working.
Exclude the generated entry from Launcher discovery. Later edits offer
**Advanced → Edit desktop file**, off by default. **Reset** restores the
published details or the executable’s defaults and the initial checkbox state.
When removing a published shortcut, show the generated file and remove
only unchanged launcher metadata. Refuse to overwrite or remove a customized
file. Test cancellation, creation, private overrides, shared edits, moves,
duplicate suppression and removal.

While Launcher is running, follow same-filesystem moves and renames of
executables and their parent folders. Monitor individual names and resolve
the new path through a Linux `O_PATH` handle. Recheck the file identity and
execute permission before saving the new path. Ignore Trash locations.
Keep the shortcut ID, pin, overrides, display preference and date added.
An unedited name follows the filename. Recheck on activation so even a
menu opened before the move uses the current file.

For cross-filesystem moves in Thunar, accept its private move notification
only for the tracked source device and inode after the original has gone.
Copies leave shortcuts unchanged. Never search the disk for similar names.
For moves missed while Launcher was stopped or copies made by other tools,
use **More → Edit… → Locate…** to choose the executable again. Validate on
Save. Cancelling the picker or editor preserves the saved path.

## Clipboard history

Use the rail button above Settings or **Super + V** to open the same launcher
view. The 36 px clipboard toggle uses the A–Z/Categories segmented well and
selected face. Click it again to return to apps. Search filters only local clips. Up/Down select rows. Click or Enter
copies the selection and closes the launcher. Paste with Ctrl+V. Escape
cancels confirmation, clears a filter, then returns to apps. Back also returns
to apps. Pinning moves a clip above Recent. Removing a row or confirming
Clear recent never clears the system clipboard. Clear recent preserves pins.

The daemon observes the regular selection via wlr-data-control, independently
of Wayfire persistence. Keep up to 100 clips and 32 MiB of payloads in memory
until daemon exit, including pins. Accept UTF-8 text up to 1 MiB and PNG up
to 8 MiB and 16 megapixels. Ignore consecutive duplicates, primary selection
and password-marked offers. Unmarked sensitive text can still be captured.
Evict oldest unpinned entries first.

Verify in an isolated Wayfire session that two successive copies can be
searched and restored with Enter and that opening apps resets the view.
Headless tests cover secret markers, filtering, limits and clearing.

## Launcher Search

Typing replaces Pinned with a preview and actions for the selected result.
Clearing the field or pressing Escape restores browse mode. Dragging a matching
app reveals Pinned during the drag, and dropping it onto Pinned resets search
back to browse mode. Only apps offer pinning, desktop actions,
restart and uninstall. File previews show the path, modification date and size
with thumbnails for local JPEG, PNG and WebP files up to 16 MiB. Ctrl+Enter
reveals a file, opens an advertised new window or opens the browser for an
inline translation. Power search results require confirmation with Cancel focused.

Copying an answer, conversion, color, time, inline translation or file path
keeps the launcher open with the current query and result selected. The
button briefly reads **Copied** and typing continues in the search field.
Toggle theme also stays open. Actions that open or focus another window
still dismiss the launcher, including **Copy prompt and open**.

Ordinary queries search the application index, Settings destinations and
local metadata. Each group is optional. Show up to five apps, three Settings
links, three open Wayfire windows, three places and recent files combined,
and two actions. A one-shot window snapshot on open and refreshed local
metadata may append results without moving the selection. Skip hidden,
private, missing and remote XBEL entries. The optional ranking history keeps
at most 256 app IDs with decaying weights and timestamps in
`$XDG_STATE_HOME/kanso/launcher-usage.json`. It never contains queries.

Use **Settings → Launcher Search** to edit the [shared preferences](../kanso-search-config/SPEC.md).
Each shortcut accepts multiple aliases. A blank list disables the shortcut.
Names match whole tokens ignoring case. Bare letters keep searching apps.
Conflicts are checked separately for leading shortcuts and target-language
aliases. The daemon watches atomic saves and retains its last valid settings.

| Example with defaults | Result |
| --- | --- |
| `refresh rate` | Open the display controls in Settings. |
| `f report` | Search filenames under Home on demand. Cancel on edit or dismissal. Ignore hidden paths, mounted subtrees, symlinks and build directories. Show up to 20 results. |
| `!g rust gtk`, `!yt piano` | Open the selected engine in the browser on Enter. Other defaults include `!w`, `!arch` and `!gh`. Type `!` to see engines. |
| `tr ja good morning` | Open the configured translation site on Enter. Try `translate JP hello`, `tr jpn hello`, `tr Japanese hello` or `tr 日本語 hello`. A direct language shortcut such as `!ja` can skip the first word. |
| `15% of 340`, `= 2*(3+4)`, `72f to c`, `0xff to dec` | Calculate locally and copy on Enter. Calculations use floating point. Integer base conversions use unsigned 128-bit values. |
| `#3b82f6`, `time Tokyo` | Copy a color representation or the current time in a city listed in the system time-zone database. |
| `~/Downloads`, `https://example.org` | Open a path or web address with the default handler. |
| `> foot` | Run a program on Enter with quoted arguments. No implicit shell evaluation. |

The unmatched-query web suggestion and inline translation start off.
When an inline LibreTranslate endpoint is configured, send text only after a
valid translation shortcut and 300 ms without edits. Enter copies the reply.
Use an endpoint that accepts keyless requests over HTTPS or HTTP loopback.
Discard stale replies and keep browser handoff available on failure.
Translation language support depends on the chosen service. Tags follow
the language, optional script and optional region form of BCP 47. The
[ISO 639 codes](https://www.loc.gov/standards/iso639-2/php/code_list.php)
supply defaults. `jp` is a convenience alias for [Japanese](https://www.w3.org/International/articles/language-tags/).

### AI assistant shortcuts

The default assistant starts at **None**. Type `!ai` with or without a
question and press Enter to open Settings → Launcher Search → AI assistants.
This setup action never sends or copies the question. After choosing a
provider, try `!ai explain snapshots`. Choosing None, removing the selected
provider or disabling it clears the assignment. Named shortcuts work
independently. Only explicit shortcuts
invoke assistants. They never receive unmatched searches or keystrokes.

| Provider | Defaults | Browser behavior on Enter |
| --- | --- | --- |
| ChatGPT | `!chatgpt`, `!gpt` | Direct link |
| Grok | `!grok` | Direct link |
| Claude | `!claude` | Direct link |
| Perplexity | `!perplexity`, `!p` | Direct link |
| Gemini | `!gemini`, `!gem` | Copy and open |
| Kimi | `!kimi` | Copy and open |
| Qwen | `!qwen`, `!quan` | Copy and open |
| DeepSeek | `!deepseek`, `!ds` | Copy and open |

A direct link such as `https://chatgpt.com/?q={query}` includes the
percent-encoded prompt. The site may send it immediately, prefill a draft,
or lose it during sign-in. The link may appear in browser history. For
copy and open, use a plain chat address without `{query}`. Enter replaces
the clipboard with the prompt and opens that address. Paste with Ctrl+V.
Clipboard managers may retain the text. Use HTTPS or HTTP on loopback for
a local service. No API key or browser extension is required.

**Provider compatibility review (December 2026).** These are best-effort
links. Reliable native prompt parameters for Gemini, Kimi, Qwen and
DeepSeek could not be confirmed. Check provider documentation and
[community link tests](https://github.com/ail-spec/ail) at each quarterly
review or when a shortcut breaks. See also the [Gemini URL discussion](https://discuss.ai.google.dev/t/opening-gemini-from-a-link-or-button-with-a-prompt-what-works-today/204335).
Test a harmless prompt such as `tea & coffee + 日本語` signed in and out,
with extensions disabled. Record whether the site preserves the text,
prefills or submits. Update the defaults, table and tests if a more reliable
URL becomes available. Keep copy and open for inconsistent behavior.
Automated checks verify URL construction and clipboard delivery with a fake
browser. They cannot verify third-party behavior. Existing saved provider
lists keep their own URLs when defaults change.

## 3. CLI & IPC Interface

| Command | Behavior |
|---|---|
| `kanso-launcher daemon [--show-on-start]` | Run the resident hidden GTK3/`gtk-layer-shell` daemon on `$XDG_RUNTIME_DIR/kanso-launcher.sock`. |
| `kanso-launcher toggle [--output <name>] [--category <id>]` | Toggle launcher visibility (auto-starts daemon if not running). |
| `kanso-launcher show --mode clipboard` | Open clipboard history. |
| `kanso-launcher show [--output <name>] [--category <id>]` | Show launcher (optionally pre-selecting a category). |
| `kanso-launcher --add-executable ABSOLUTE_PATH` | Ask the daemon to add an application. Confirm before saving. AppImages are copied without launching. |
| `kanso-launcher hide` | Hide launcher if visible. |
| `kanso-launcher register-handler MIME ABSOLUTE_PATH` | Wait for review and print the desktop ID after saving. Cancellation succeeds without output. |
| `kanso-launcher launch -- executable:ID FILE...` | Open local files with a registered executable shortcut. |
| `kanso-launcher launch [--action <action-id>] -- <desktop-id>` | Ask the running daemon to launch an indexed entry or its declared desktop action. Exit 0 means accepted. Exit 1 means the daemon rejected or failed to spawn it (and already notified the user). Exit 3 permits taskbar fallback when the request was never sent or explicitly declined. Exit 4 means the IPC outcome was uncertain (no retry; caller may notify). Other failures must not be retried automatically. |
| `kanso-launcher xwayland -- PROGRAM [ARG ...]` | Execute a standalone program once with the same X11 environment. Requires `DISPLAY`. Preserves argument boundaries, uses no daemon IPC and saves no preference. |
| `kanso-launcher reload` | Reload config, Acrylic CSS tokens, taskbar anchor geometry, and `.desktop` index in the running daemon. |
| `kanso-launcher status [--json]` | Report daemon reachability and visibility state. |
| `kanso-launcher quit` | Gracefully stop the running daemon. |
| `kanso-launcher check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): validates config, taskbar anchor resolution, `.desktop` indexing, and category counts. |
| `kanso-launcher search QUERY [--json]` | Inspect grouped results without launching anything, sending text to a service or accessing Wayfire. An explicit file shortcut runs the scan. Inline translation returns its browser action. |
| `kanso-launcher list [--category <id>] [--json]` | **Headless inspection mode**: dumps discovered categories and applications for scripting and CI tests. |
| `kanso-launcher --dry-run` | Headless summary of resolved paths, anchor geometry, and indexed apps without opening a window. |

---

## 4. Extensible Configuration & Future Roadmap

Configuration lives at `~/.config/kanso/launcher.json` (`schema_version = 1`, optional—clean defaults apply when absent). The core data model (`LauncherConfig`, `CategoryId`, `LayoutMode`, `ItemProvider`, `LauncherItem`, `LaunchAction`, `IpcCommand`) is intentionally structured to support the following planned milestones without breaking changes:

### Planned Roadmap

1. **Advanced Item Arrangement (`layout::Grid` & `layout::FreeCanvas`):**
   * Schema-ready `LayoutMode` supporting:
     * `List` *(MVP default)* — classic vertical list.
     * `Grid` — Windows 10-style resizable/reorderable pinned tile grid alongside the app list (drag-and-drop reordering, tile sizes, groups).
     * `FreeCanvas` — desktop-like 2D free-placement canvas inside the launcher area with persisted `(x, y)` coordinates, optional snap-to-grid, and drag-and-drop.
2. **Custom Categories (`CategoryId::Custom`):**
   * User-created custom categories persisted in `launcher.json` (custom name, icon, ordering, pinned/included desktop IDs, optional hide/rename of built-in categories) with UI editing and drag-to-categorize.
3. **Modern Launcher Enhancements:**
   * **Right-Click Context Menus:** Launch in new window, Pin/Unpin to Start, **Pin/Unpin to Taskbar** (syncing live with `~/.config/sfwbar/pinned.conf` via `sfwbar` file-watch hook), Open `.desktop` location / App properties.
   * **Thin `sfwbar` Integration Hooks:** Active `#start_btn.active` highlight while open, auto-hide suppression while open, and per-monitor / centered-bar button-offset anchor hints.
   * **Frecency & Recent Apps:** Optional "Pinned / Frequently Used" section and recently installed app badge.
   * **`kanso-settings` Launcher Page:** Visual controls for launcher size, layout mode, custom categories and power button behavior.

---

## 5. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) libraries.
* Never steal global keybindings outside `wayfire.ini` (Wayfire remains the single source of truth for shortcuts so all bindings stay inspectable in `wcm`).
* Never bundle heavy web/JS/QML runtimes (Electron, GJS, Qt/QML).

---

## 6. Automated Acceptance Contract

* Verify overrides and explicit saves, resets, blank names, protected desktop files, unmodified launch arguments and pin refresh. Check Add and Cancel, duplicate and non-executable paths, and removing a shortcut without deleting its target.
* Exercise Properties with changing permissions and a native executable. Test renames, folder moves, reuse of the old name, copies and moves between filesystems, immediate activation and a daemon restart. Check Trash, restoration and manual location recovery.
* Run `scripts/tests/test-thunar-add-to-launcher.py` and `scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_launcher_drop.py /usr/bin/sfwbar` against the updated packages. Check hover, early leave, quick drop and invalid files. In isolated Wayfire drag an executable from Thunar via Start into the open launcher. Verify only Add saves the exact path and no program runs.

* Check shortcut rebinding, conflicts, URL escaping, on-demand files, ranking, math, time and language aliases in a private home. Verify the CLI makes no network request.
* In isolated Dark and Light sessions at both text sizes, verify preview selection, pinning, copy, power cancellation, stale file lookup cancellation and shortcut reload. Verify title-based window restoration in isolated Wayfire.

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across the `apps/kanso-launcher` workspace.
* Headless CLI checks (`kanso-launcher check`, `kanso-launcher list --json`, `kanso-launcher --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Run the ignored GTK cases via `make test-ui-apps` in isolated sessions. Check a long custom category and its count in a narrow pane at 150% text size in both themes.
* In Dark and Light, open a pinned tile's context menu and its **More** submenu over colorful icons. Check that the icons do not interfere with commands. Check the [shared command menu fill and opacity endpoints](../../docs/design-system.md#floating-command-menus). Check the same treatment on the Power menu.
* Check that all three menus mirror the window outline when **Follow Window Outline** is enabled. With it off, verify a custom shell outline and a disabled shell outline without changing the menu fill.
* Check that the shadow follows the rounded edges and fades gradually below the bottom edge of each popup in both themes. The shadow belongs to the GTK popup decoration. Opening **More** or moving the pointer into it must leave the parent menu in place.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Run `scripts/run-isolated-session.py -- python3 scripts/tests/test_launcher_session.py apps/kanso-launcher/target/debug` after building the workspace. Check cold launch, minimized restore, a successful command that produces no window, and a real second window retaining focus.
* Toggle **More → Use XWayland** from the app list and pinned tile context menus, check that **Use XWayland** does not appear at the top level and that managed entries retain **Edit…** without **Use XWayland**, check the saved preference, then toggle it off. Verify that only the selected desktop ID receives the override, including new-window actions. In an isolated Wayfire session with a dual-backend tray client, check the header close button, Alt+F4, restore from the tray, relaunch and Quit while hidden.
* Verify taskbar handoffs and ambiguous replies, early exit observation, missing executables, failed portal checks, exact sandbox identification, PID reuse, save prompts, and protected-process parity with `kanso-kill-app`.
* Live Wayfire verification: daemon starts cleanly, attaches flush to `sfwbar`, opens with All Apps (A–Z default, icon switcher to uncollapsed Categories) on the left and Pinned Apps (draggable grid/free-canvas with Big/Small tile sizing) on the right, launches apps detached, and toggles/dismisses cleanly.

## Launch feedback

Launch applications without drawing a spinner beside the pointer or
forwarding process IDs to the compositor. Check launcher and taskbar
requests, GIO desktop launches, early failure notifications and successful
handoffs. A delayed launch must leave the native cursor available.
