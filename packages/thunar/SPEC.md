# Thunar file chooser on Kanso OS

## File dates

Use the display language for weekday and month names in file timestamps.
Keep regional date order, separators and clock conventions. With English
menus and German formats, check that a file modified two to six days ago
shows an English weekday in Simple mode and a 24-hour time in Short mode.
Check Long and Custom formats as well, including escaped percent signs.

## Breadcrumb overflow

Use the path arrows or wheel to reveal hidden folders without navigating.
Wheel up reveals parents and wheel down reveals descendants. Fade the
outer visible segment at each overflowing edge, leaving the arrows clear.
Check long paths in both directions, then widen the window to fit the path
and verify that the fades disappear.

## Archive activation

When Kanso Archives is the default, activating one local archive extracts
it beside the original. Group Open Archive and Extract Archive... together.
Open Archive browses the archive and Extract Archive... opens the destination form.
Keep creation and compression actions off archive selections. Respect other default handlers. Verify both paths with
`scripts/tests/test-thunar-archives.py` in an isolated session.

## File manager selection menus

Use the [Quick bar](../../docs/design-system.md#command-menu-spacing) in
standard views for selected files and folders. With one folder selected,
Paste Into Folder targets that folder. Otherwise Paste targets the current
directory. Keep Bulk Rename for multiple items. The Trash icon always
requests Trash, including with Shift held. Keep ordinary menu rows in
Trash, in file choosers, and when editing text.

Run `scripts/tests/test-thunar-clipboard-image-paste.py` against the built
binary. Check command names and geometry, empty clipboard state, image paste
into a folder, and ordinary background paste. In an isolated session verify
pointer and keyboard access, tooltip labels, Trash recovery, and Save Here.

Offer **Properties → General → Add to Launcher…** and **Send To → Add
to Launcher…** for one local regular file with execute
permission and a UTF-8 path free of control characters. For regular non-symlink desktop files and AppImages, offer Add to Launcher
directly in the selection menu and in Properties even without execute permission.
Omit it for folders, multiple selections, Trash and file choosers.
Update the Properties button when the filename or permissions change.
Pass the absolute path as one argument to
`kanso-launcher --add-executable`. The launcher reviews executable and desktop commands and integrates new AppImages without running them.
Thunar leaves the file in place and never runs it through this action.

When a move requires copying a local executable to another filesystem,
send `org.kanso.Thunar.ExecutableMoved` privately to `org.kanso.Launcher`
after successful source removal. Include the original path, actual
destination, source device and inode. Never broadcast paths, start the
launcher, or report ordinary copies, skipped files or failed removals.

Run `scripts/tests/test-thunar-add-to-launcher.py [path-to-thunar]` to check
Properties and menu eligibility, cancellation, direct and hover drops,
copy and move behavior and explicit launch of a filename containing
spaces, punctuation and non-ASCII characters. Use
`--launcher-dir` and `--sfwbar` to test staged packages before installation.

## Scope

Kanso ships the FileChooser portal backend in the patched Thunar package.
Each request opens a ThunarWindow with the native folder views, Places,
history, breadcrumbs, menus, status bar and preview panes. It reads the
same bookmarks, devices, XFConf preferences and GVfs highlight metadata.
Bookmark edits and folder color changes in the displayed directory should
appear while the dialog is open, preserving the typed filename.

The dialog starts with Thunar's view, sort order, hidden-file setting,
preview visibility and sidebar width. Search sits to the right of the
current path, next to the preview toggle, matching Thunar's toolbar. Switch
views from the background context menu or with Thunar's shortcuts. The
toolbar omits the view selector. The bottom row groups New Folder, Cancel
and the caller's primary action in that order.

On opening or changing folders, the chooser matches a Thunar tab showing
that folder. Active tabs take priority over background tabs, and a search
uses the view from before the search. The chooser asks the running file
manager via `org.xfce.Thunar.GetFolderView` without starting it. If there
is no match or no reply within 50 ms, the chooser uses the folder's saved
view when directory-specific settings are enabled, then Thunar's default
or Last Active View. A manual view change replaces the fallback for that
dialog only. It leaves Thunar's preferences and folder metadata intact.

With previews enabled, maximizing the chooser opens Thunar's right pane
with file details, image previews and text snippets. Restoring the window
returns to the embedded preview. The chooser keeps its geometry, view
choice, open tabs and automatic preview placement out of the regular
window's saved session.

Right-click files, folders, empty space, Places and breadcrumbs for
Thunar's native commands. File operations take effect immediately and
survive Cancel. Double-clicking a folder name navigates into it. Double-clicking
a file or pressing Enter in the listing confirms the selection for the
caller. To launch a file explicitly, use its context menu.

When a modal chooser opens Properties, the child dialog takes input until
it closes. Closing Properties returns control to the same chooser without
answering the request. Nonmodal choosers keep Properties nonmodal.

In Details view, scrolling to the end of a full list reveals 32 logical
pixels of background below the last row in both Thunar and the chooser.
Right-clicking there opens the current folder's menu. The gap stays visible
when resizing at the bottom. Short lists use the space they already have.

## Scrollbars

Thunar and its file chooser follow the [Kanso scrolling rules](../../docs/design-system.md#scrolling).
Reserve space for each visible scrollbar in file views, sidebars, previews
and dialogs. The separately built Custom Actions plugin uses the same
`kanso-scrollbars.h` helper as the main application.
Keep pane resize handles clear of both the scrollbar and the
selection gutter. A press beside the painted thumb within its target must
grab it without selecting a file, opening a shortcut or resizing a pane.

Run `scripts/tests/test-thunar-details-drag.py [path-to-thunar]` to check
the center and edges of the thumb in Places, both sides of a split list
and horizontal Compact view. Check that dragging continues outside the
track, release stops it and clicking the empty track centers the thumb.

## Routing and lifecycle

* The Wayfire system default and the new-user template prefer
  `org.freedesktop.impl.portal.FileChooser=kanso;gtk`. On upgrade, the
  one-time migration replaces the old single `gtk` route in the user's
  `xdg-desktop-portal/portals.conf`. It preserves other routes. To opt
  out after migration, set the value to `gtk` and start a new session.
* Firefox defaults to `widget.use-xdg-desktop-portal.file-picker=1`.
  Profiles can override it. The download setting that decides whether
  to ask for a destination remains unchanged. Applications using private
  dialogs keep their own UI.
* D-Bus activates `thunar --kanso-portal` in a separate process. Only the
  desktop portal may open or close requests. Each gets its own window
  attached to the supplied parent when supported. Losing the broker
  cancels outstanding requests. Idle shutdown checks every 60 seconds
  and keeps the process alive while native job or other windows remain.
* `thunar --kanso-chooser` opens a standalone Save As dialog for development
  and prints the chosen file URI on acceptance. It writes no file.
  Ordinary Thunar startup and file manager registration are unchanged.

## Selection behavior

In Thunar and the chooser, use the same neutral drag frame and translucent
fill in Details, Icons and Compact. Keep hover and selection grayscale on
files, folders and sidebar rows, including Places, Recent, Devices and
Network. Inactive windows keep a subtler selection. Preserve custom file
highlights, the folder icon color preference and the active tab accent.

* `OpenFile` supports files, directories and multiple selections. For
  sandboxed apps, opening is read-only unless the user allows editing.
  The desktop portal handles document export and permissions.
  For a host app opening one file, Kanso’s portal forwards GTK3’s
  `current_file` hint and fills in the parent folder if absent. Select a
  regular file directly inside the starting folder and wait for confirmation.
  Verify with the native GTK client in `scripts/tests/test-thunar-chooser.py`.
* `SaveFile` accepts a suggested name or file, selects the stem for
  editing and handles name collisions safely. When the destination file
  already exists, the conflict dialog offers **Save as New** (with an
  incremented filename such as `untitled 2.png`, continuing small trailing
  counters while preserving compound extensions, 4-digit years and
  zero-padded suffixes), **Replace**, and **Cancel**. **Save as New** is
  focused and selected as the default action so pressing Enter saves safely
  as a new file without overwriting. Choosing **Replace** in portal mode
  moves the existing file to the Trash before returning the destination URI
  and keeps the chooser open if the target changed or Trash failed. Omit
  **Replace** when Trash is unavailable. Standalone `--kanso-chooser`
  remains read-only. Thunar's own file conflict
  dialogs and overwrite jobs follow the same rule: **Save as New** is the
  focused default action, and replacing an existing file moves it to the
  Trash instead of deleting it permanently (while folder-onto-folder
  replacement continues to merge). Clicking the Save button (or
  activating the filename entry) saves in the currently open folder even
  when a folder is selected in the listing instead of opening that
  folder; only a single selected file redirects replacement to its own
  directory (such as a recursive search match). After navigation, Enter
  or keypad Enter in the listing saves in the displayed folder when
  nothing is selected. Enter opens an explicitly selected folder. Going
  up a level leaves the previous folder unselected. Typing printable
  characters while focus is outside editable controls focuses the
  filename entry, selects its stem to preserve the extension, and edits
  the filename instead of starting GTK/Exo type-ahead search. Search is
  invoked via `Ctrl+F` or the toolbar Search button and follows Thunar's
  own recursive search behavior (opening a matched folder enters it, and
  overwriting a matched file confirms its full path).
* `SaveFiles` selects a directory and generates distinct names in request
  order, including for collisions within one batch.
* In both save modes, a single folder's context menu starts with
  **Save Here** and a separator. The command saves directly into that
  folder without navigating, including from Places and breadcrumbs.
  It uses the entered filename, filters, choices and normal replacement
  checks. File, background and Open menus omit this command.
* File types, active filters, choices and action labels come from the
  caller. Accepted destinations must resolve to local file URIs, including
  accessible GVfs mounts. The calling application writes the files.

## Side Preview

Align pictures and icons to the top of the right pane, centered horizontally.
Keep the filename, file type and metadata just below the picture. The draggable
divider sets a maximum picture height and the height of text previews. Shorter
pictures leave the extra space below the details. Resizing the pane or switching
files preserves the user's limit. Double-click the divider to reset it.

In automatic mode, enlarge small images to 256 logical pixels on the long
edge when space permits. Drag the divider to zoom in or out within the pane.
Preserve the aspect ratio and use nearest-neighbor sampling when enlarging
source pixels so pixel art stays sharp. Keep smooth downscaling for larger
images. Dimensions always reports the original image size.

When switching local images, keep the previous preview intact until the new
picture and details can appear together. Update Dimensions and Size in place.
Ignore transient deselection during a row click and late results from earlier
selections. A real deselection shows the empty state.

Run `scripts/tests/test-thunar-standalone-preview-resizable-split.py [path-to-thunar]`
to check spacing, pixel edges, rapid image changes, dragging and reset,
and restoration of the saved height across selections and launches.

## Closing multiple tabs

Use one Kanso modal card for closing a window or the other split pane.
Show the number of affected tabs. Keep Close Tab available only for the
window prompt. Focus Cancel initially. Enter, Escape and dismissing the
dialog leave the tabs and confirmation preference intact. Apply **Do not
ask me again** only after a close action. Re-enable the warning in
**Preferences → Behavior → Tabs and Windows**.

Run `scripts/tests/test-thunar-close-tabs.py [path-to-thunar]` to verify the
responses, counts and preference in a private session. Check both themes
at normal and enlarged text sizes. The parent dims while the card is open
and becomes interactive again after cancellation.

## Set as wallpaper

In a Wayfire session the wallpaper plugin opens `kanso-settings
--set-wallpaper IMAGE` for one local JPEG, PNG, WebP, GIF, BMP, TIFF or
QOI image. Pass the filename as one argument. Keep other desktops' handlers.
In an isolated session, use a filename containing spaces and an apostrophe.
Verify that the context action opens Appearance, applies the image and
highlights its thumbnail. Repeat with Settings already running.

## Open With / Set Default Application search

Place a `GtkSearchEntry` directly above the application tree in Thunar's
`ThunarChooserDialog` (**Open With** / **Set Default Application**) and focus it
when the dialog opens. Typing filters applications instantaneously across all
categories by case-folded multi-token substring match against app name, display
name, generic name, description, executable, desktop ID and desktop keywords.
Hide empty categories and `"None available"` placeholders while filtering, and
auto-select the first matching application so Enter activates it immediately.
Pressing `Down` from the search entry moves selection and focus into the list,
`Ctrl+F` returns focus to search, and `Escape` clears non-empty search text
before a second `Escape` cancels the dialog. When no applications match, show an
in-place empty state with a **Clear Search** button without resizing the dialog.
Expanding **Use a custom command** disables the search bar alongside the list.
Convert filter iterators back to the underlying `ThunarChooserModel` before
**Remove Launcher** or **Forget Association**.

**Add Application…** opens the native single-executable picker and asks
Kanso Launcher to review a handler for this file type. Cancel leaves the
selection unchanged. After saving, clear search, rebuild the model and
select the returned desktop ID without opening the document or changing
the default checkbox. Disable registration during custom command entry.
Pass a launcher binary directory as the second test argument to exercise
cancellation, registration, selection and literal multi-file forwarding.

Run `scripts/tests/test-thunar-chooser-search.py [path-to-thunar] [launcher-bin-dir]` in an
isolated session to verify initial focus, live filtering, empty-state recovery,
keyboard navigation (`Down`, `Ctrl+F`, two-step `Escape`), custom-command
sensitivity, and accepting a filtered application.

## Inline left-column application menu

Clicking Thunar's toolbar **Menu** toggle button opens **File**, **Edit**,
**View**, **Go**, **Bookmarks**, **Settings**, and **Help** inline at the top
of the left column directly above **Places** (or the Tree pane) rather than as
a floating context menu. **Settings** (also present in the horizontal menubar)
groups **Configure custom actions...** (all `thunarx` preferences providers)
and **Preferences...**, keeping them out of **Edit**. Wrap the vertical
`GtkMenuBar` (`GTK_PACK_DIRECTION_TTB`) in a
`GtkRevealer` (`SLIDE_DOWN`, 180 ms ease-out, snapping immediately when GTK
animations are disabled) inside a recessed Kanso well (`@kanso_bg_recessed`,
10 px radius, matching the breadcrumb pathbar and pane tab track) so the left
column extends smoothly downward without shifting the pane divider
horizontally. Give each row a leading 16 px symbolic category icon, mnemonic
label, trailing `pan-end-symbolic` chevron, immediate pointer-hover highlight
before clicking (`.kanso-hovered`), and a top-lit satin active pill while its
submenu is open (`.kanso-submenu-open`). Keep the toolbar button checked while
open, show each category's submenu to the right of the left column without
obscuring **Places**, and collapse the drawer automatically when a submenu
command is activated, when the toolbar **Menu** button is clicked again, when
`Escape` is pressed with no inner prompt or submenu open, or when the horizontal
menubar is enabled. If the side pane is hidden (`F9`), show the left column
temporarily without revealing the embedded image preview and hide it again once
the menu collapses, preserving `last-separator-position`.

Run `scripts/tests/test-thunar-sidepane-menu.py [path-to-thunar]` in an
isolated session to verify smooth vertical reveal above **Places**, submenu
placement, command activation and auto-collapse, two-step `Escape`, hidden
sidepane handling, `Ctrl+M` menubar interaction, and reduced motion.

## Select by Pattern

Present **Edit → Select by Pattern...** (`Ctrl+S`) in a fixed-size Kanso modal
card over a dimmed parent window whose width and height never change across
category picks, long patterns, option toggles, error messages or selection
states. Plain text matches anywhere in a filename; `*` matches any characters,
`?` matches one character, and commas combine multiple patterns (e.g.
`*.png, *.txt`). Always show all seven static **Quick pick** chips (**Folders**,
**Images**, **Videos**, **Audio**, **Documents**, **Text**, **Archives**) with
live item counts for the current folder; clicking any file category inserts and
toggles that category's complete static extension list rather than filtering to
extensions currently present in the folder. Include four clickable **Pattern
examples** (`draft`, `report_*.pdf`, `IMG_????.png`, `*.png, *.txt`) — clicking
an already-active unedited example a second time clears the pattern — and a
fixed 2×2 **Options** grid (**Case sensitive**, **Match diacritics**, **Use
regular expression**, and **Add to current selection**, kept in place and
disabled when nothing is selected) with extruded checkboxes. Update the
ellipsized live match count and fixed-width **Select N** primary button on
every edit, disabling **Select** on zero matches or invalid regex syntax.

Run `scripts/tests/test-thunar-select-by-pattern.py [path-to-thunar]` in an
isolated session to verify static quick picks, full extension lists, geometry
invariance (no dialog resize), pattern examples, comma patterns, options
(case sensitivity, regex validation, and disabled/enabled add-to-selection),
live counts, and actual view selection.

## File operations

Follow the [user file safety policy](../../docs/design-system.md#user-file-safety).
Apply it to native Thunar windows and to file operations inside the chooser.

* **Delete** preflights the whole selection. In a mixed selection, show
  how many items can be trashed and how many will remain. Cancel is the
  default. If none can be trashed, leave them in place. A later Trash error
  stops the job and reports the failure without offering permanent deletion.
* **Shift+Delete**, deletion within Trash and **Empty Trash** require
  affirmative confirmation. Enter and Escape initially cancel.
* **Undo** of copy, create and link operations moves the created targets to
  Trash. Cancelling leaves Undo available. Redo repeats the operation.
  Recover edited copies or added folder contents from Trash.
* Create Document, Create Folder and Create Link share **Save as New**.
  Record only the actual successful destinations. Never replace a directory
  during creation. Folder merges handle conflicts on individual children.
  Partial copies must leave unrelated `.partial~` files untouched.
* **Inline rename** — In Details, Icon and Compact views, F2 and Rename
  edit a single selected item's label. Use a recessed field with a neutral
  border even on focus. Only the selected text gets the accent fill. Cover
  the original label in both themes. At the default text size, leave equal
  space above and below the selection inside the field without shifting the
  filename baseline or resizing rows. The editor must stay on the selected
  row even at the bottom of a long list with the 32px background gap visible.
  Select the stem for files and the
  full name for folders. Enter or clicking another item commits. Escape
  cancels. Keep Bulk Rename for multiple selections, the launcher choice
  for desktop files and the dialog fallback when no editable cell exists.
* **Rename conflicts:** When renaming a file or folder to a name that already
  exists (inline, via the Rename dialog or Properties), prompt instead of failing with
  a hard error. Focus **Cancel** as the default action so pressing Enter or
  Escape leaves both items untouched, and offer **Rename as New** (using the
  next available numbered filename, advancing automatically if occupied) and
  **Replace** (moving the existing regular file or symlink to the Trash after
  verifying it has not changed). Omit **Replace** for directories, items in
  Trash, or locations where Trash is unavailable. Verify with
  `scripts/tests/test-thunar-rename-conflict.py`.
* **Create Document templates:** `kanso-desktop-config` ships default templates
  under `/usr/share/kanso/templates/` (starting with an empty 0-byte
  `Text File.txt`) and seeds them once into each user's resolved
  `XDG_TEMPLATES_DIR` (`~/Templates` or localized equivalent) at login without
  overwriting existing files or restoring templates the user removes. Zero-byte
  templates in Create Document menus and create dialogs resolve their icon and
  MIME type from their filename extension instead of `application/x-zerosize`,
  while **Empty File** uses the blank `application-x-zerosize` icon when
  provided by the active icon theme. In the Create Document dialog for
  templates with an extension (such as `Text File.txt`), the editable text
  entry holds only the filename stem and the extension (e.g. `.txt`) is
  displayed as a read-only dimmed label to the right of the entry (re-attached
  on confirm without duplicating it if typed), while **Empty File** and
  **Create New Folder** keep a single unrestricted text field.
* **Expandable Folders in Details view** — In Thunar and the chooser, click
  a folder icon to expand or collapse it in place. Use the Papirus palette
  and preserve special-folder badges. Closed folders have a single seam
  beneath the tab with no visible paper. Expanded folders show a sheet
  behind a front flap that flares equally on both sides. Keep both shapes
  within the same icon bounds at every zoom.
  Indent children and draw one thin vertical guide under each ancestor
  icon. Keep the Name column free of separate arrows. Scale the target
  and indentation with icon zoom.
  Folder names follow the normal activation preference. Preserve Left and
  Right navigation, modifier selection and dragging from the icon. With
  Expandable Folders off, icons behave like the rest of their rows.
* **Details (List) view file dragging** — Drag a file or folder from any
  column. An unselected row replaces the prior selection. Dragging a selected
  row carries the entire selection. Preserve Ctrl+click toggles, Ctrl+drag
  copies, Alt+drag and Shift range selection.
  Reserve half the theme’s expander width before the first column in file
  rows only. Measure the leading header’s usual title inset from the pane
  edge. Its hover, pressed state, bottom border and sort target extend to
  that edge. Keep the sidebar and split view resize targets between panes
  so the whole strip can start a selection.
  Keep this space available with expansion disabled or columns scrolled.
  Dragging there selects the rows from start to finish, even
  over selected rows or in a full window. A plain click clears selection.
  Draw the selection rectangle over the entire list, including the gutter
  and blank space below the last file. Keep all four edges visible as the
  frame crosses the last row or shrinks. Release or Escape clears the frame.
  Extend hover, selection and custom file and folder backgrounds through
  the gutter to the pane edge. Keep hover aligned with the row even at
  fractional pointer positions and clear it when entering the header.
  Keep the one-pixel row gap clear. When a colored row is selected or
  hovered, preserve its custom color behind the guides and icon and blend
  into the interaction color across the name.
  Keep the bottom gap available for selection and background menus.
  Run `scripts/tests/test-thunar-details-drag.py [path-to-thunar]` to check
  transfers, nested icon toggles, guide alignment, keyboard navigation,
  selection in both directions, frame visibility and cleanup, and recovery
  after a missed button release.
  Keep Exo's drag handlers synchronized and flush
  pending selection updates before collecting the dragged files.
* **Places drop preview:** Drag a folder between shortcuts. Rows separate
  around a translucent folder and name at the insertion point. Show
  “Add to Places” directly below the active ghost, including near the
  bottom of the pane. Hide this hint when reordering an existing shortcut
  or leaving the gap. Release to add a shortcut without moving the folder.
  Drag an existing shortcut to
  preview the new order with a single row of space reserved for it.
  Both previews ease open and closed over 150 ms. Reverse direction during
  the transition and check that rows continue from their current positions.
  With GTK animations disabled the final layout appears immediately.
  Over a valid destination, use the system accent across the rectangular
  row with the usual 1 px separator. Show the action and destination in a
  themed tooltip above the destination when space permits. Show it
  immediately. Check Desktop, Trash, copy modifiers and
  cancellation. Leaving closes the gap. Hit testing stays fixed throughout.
* **Sidebar Recent and collapsible categories:** The shortcuts sidebar
  displays categories in order **Places** -> **Recent** -> **Devices**
  -> **Network** using colored Papirus icons by default
  (`misc-symbolic-icons-in-sidepane=false`, with `Kanso-Dark`/`Kanso-Light`
  defaulting all generic Papirus folders to neutral gray so folders are never
  blue by default, and exposing `22x22/devices/drive-harddisk.svg` and
  `24x24/devices/drive-harddisk.svg` so `File System` and mounted disks are
  never shadowed by Papirus's monochrome panel icon; Thunar **Edit ->
  Preferences -> Display -> View Settings -> Folder color** lets the user
  choose *Gray* [default, keeping folder icons neutral gray] or *System Accent*
  [optional, live-tinting folders to match any chromatic system accent via
  per-user A/B icon theme overlays through `kanso-settings appearance
  --folder-color`], while Details view column sort arrows
  stay neutral `@kanso_fg_muted`). **Recent** pins **Recent Files** (`recent:///`,
  replacing the former `Recent` entry in Places, using the `text-x-generic`
  icon) on top and lists up to 8 most-recently-visited folders below it
  (persisted via Xfconf `recent-places`, excluding virtual schemes, with
  `Add to Places`, `Remove from Recent`, and `Clear Recent` context actions).
  Every category header shows a left-side symbolic disclosure triangle pointing
  down (`pan-down-symbolic`) when expanded and sideways (`pan-end-symbolic`)
  when collapsed, followed by a 24 px colored Papirus category icon
  (`user-bookmarks` for **Places**, `accessories-clock` for **Recent**,
  `drive-multidisk` for **Devices**, and `network-server` for **Network**;
  switching cleanly to `*-symbolic` equivalents if a user enables
  `misc-symbolic-icons-in-sidepane`) before the bold category title; child
  items underneath are indented one step to the right of the category icon
  (aligned beneath the category title like files inside a folder). Clicking a
  header toggles collapse/expand cleanly and persists state via Xfconf
  `collapsed-shortcut-groups` without altering right-click visibility
  checkmarks.

## Verification

Run `scripts/tests/test-thunar-safe-replace.py` against an installed or
specified binary. In an isolated Wayfire session verify conflict focus and
numbering, stale confirmations, Trash failure, partial transfers, folder
merges, file and link creation, mixed selections, cancellation of permanent
actions, edited-folder recovery and Redo. Check the original path and file
contents in Trash. Run `python3 -m unittest discover -s scripts/tests -p
'test_thunar_*.py'` for patch and packaging checks.

Run `make lint-strict` for packaging, configuration and migration checks.
Run `scripts/tests/test-thunar-chooser.py` on Kanso with the installed
package or pass a built Thunar binary as its only argument. The script
starts a private session with headless Wayfire, AT-SPI and the real desktop
portal. It verifies parenting, live Places and highlight updates, filename
preservation, unfocused typing to rename without invoking type-ahead search
in Details and Icon views, filters and choices, `Ctrl+F` and toolbar-button
recursive search, safe Save as New collision defaults (Enter saves as a
numbered new file without modifying the original), Trash-on-Replace in
the portal Save As dialog, directory creation, multi-selection, batch
collisions and independent cancellation. It also
checks saving in the currently open folder when clicking Save with a
selected folder, saving with Enter after folder, Places and breadcrumb
navigation, exercises the native menus, copies a file into a folder, verifies preview
placement on maximize and restore, and closes a request during a menu.
In small Save and file manager windows, it checks that the last item and
the space below it open different menus after scrolling and resizing.
It also clicks the Highlight tab and Close button in file and folder
Properties and checks that the Save dialog accepts clicks afterward.
For Save Here, it checks menu order, invalid names, the selected filter
and the exact replacement destination for a bookmark.
View checks cover Last Active View, an explicit default, a bookmarked
folder with its own view and two open tabs using different views. Switching
views in Save must preserve the filename and Thunar's last view.

For visual checks, use an isolated session in both Kanso themes. Open
multiple folder tabs and change the system accent. Check that the selected
tab in each pane follows the accent, including during reorder and when the
window loses focus. Check the title and close icon against the accent on
hover and press. The current breadcrumb keeps its neutral fill. Check
Details, Icons and Compact with a saturated accent. Drag across files and
empty space and verify the frame, fill and selected items stay gray. Navigate
to a bookmark and check that the sidebar selection stays gray and the same
folder highlights appear in a normal Thunar window and the chooser.

## Executable launch feedback

After a successful Wayland launch, sweep the Kanso Settings focus glint
once across the selected executable or desktop shortcut in the active tab.
Use the 740 ms diagonal sweep and theme-aware colors without a rim or
outline. Ease in at the leading edge and fade the light to transparent
over the last 30% of the surface. Join the icon and filename in Icons
and Compact. In Details, span the entire visible selection from the pane
edge, including the fixed gutter. Keep the header and row gap clear.
Preserve selection and custom highlights. With GTK
animations off, skip the glint and keep the 1.5 second status message.

Show “Starting <name>…” for direct execution. Use “Opening <name>…” when
handing off to the AppImage prompt, since the user may still cancel.
Keep launch feedback local to Thunar. Leave the native pointer alone for
executables, shortcuts, GIO launches and AppImage handoffs.

Run `scripts/tests/test_launch_feedback.py PLUGIN_DIR THUNAR` with and
without `--icons` via the isolated session helper. Check one launch per
double-click, light in the gutter, left-to-right motion, no bright edge,
a soft fade, no pointer ring and early failure notification. Check Enter on
a desktop shortcut, reduced motion and cancellation of an AppImage prompt.
Immediate spawn failures keep their native error. Successful handoffs and
timeouts stay quiet.
