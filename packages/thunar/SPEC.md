# Thunar file chooser on Kanso OS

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
survive Cancel. Double-clicking a folder navigates into it. Double-clicking
a file or pressing Enter in the listing confirms the selection for the
caller. To launch a file explicitly, use its context menu.

When a modal chooser opens Properties, the child dialog takes input until
it closes. Closing Properties returns control to the same chooser without
answering the request. Nonmodal choosers keep Properties nonmodal.

In Details view, scrolling to the end of a full list reveals 32 logical
pixels of background below the last row in both Thunar and the chooser.
Right-clicking there opens the current folder's menu. The gap stays visible
when resizing at the bottom. Short lists use the space they already have.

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

* `OpenFile` supports files, directories and multiple selections. For
  sandboxed apps, opening is read-only unless the user allows editing.
  The desktop portal handles document export and permissions.
* `SaveFile` accepts a suggested name or file, selects the stem for
  editing and handles name collisions safely. When the destination file
  already exists, the conflict dialog offers **Save as New** (with an
  incremented filename such as `untitled 2.png`, continuing small trailing
  counters while preserving compound extensions, 4-digit years and
  zero-padded suffixes), **Replace**, and **Cancel**. **Save as New** is
  focused and selected as the default action so pressing Enter saves safely
  as a new file without overwriting. Choosing **Replace** in portal mode
  moves the existing file to the Trash before returning the destination URI
  (warning explicitly if Trash is unavailable on that location, and keeping
  standalone `--kanso-chooser` read-only). Thunar's own file conflict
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

## Verification

Run `make lint-strict` for packaging, configuration and migration checks.
Run `scripts/tests/test-thunar-chooser.py` on Kanso with the installed
package or pass a built Thunar binary as its only argument. The script
starts a private session with headless Wayfire, AT-SPI and the real desktop
portal. It verifies parenting, live Places and highlight updates, filename
preservation, unfocused typing to rename without invoking type-ahead search
in Details and Icon views, filters and choices, `Ctrl+F` and toolbar-button
recursive search, safe Save as New collision defaults (Enter saves as a
numbered new file without modifying the original), Trash-on-Replace in both
the portal Save As dialog and Thunar copy/move operations (plus folder-merge
preservation), directory creation, multi-selection, batch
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

For visual checks, use an isolated session in both Kanso themes. Check
Details, Icons and Compact, navigate to a bookmark, and verify that the
same folder highlights appear in a normal Thunar window and the chooser.
