# Thunar file chooser on Kanso OS

## Scope

Kanso ships the FileChooser portal backend in the patched Thunar package.
The chooser shares Thunar's shortcuts pane, history, breadcrumb buttons,
file model, cell renderers, GTK styling and thumbnail service. It reads the
same bookmarks, devices, XFConf preferences and GVfs highlight metadata.
Bookmark edits and folder color changes in the displayed directory should
appear while the dialog is open, preserving the typed filename.

The dialog starts with Thunar's view, sort order, hidden-file setting,
preview setting and sidebar width. Changing a view in the dialog is local to
that request. Manage bookmarks and highlights in the file manager. The
chooser omits tabs, context menus, file launching and file management
actions except explicit folder creation.

Search sits between Forward and the current path. The bottom row groups
New Folder, Cancel and the caller's primary action in that order.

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
  cancels outstanding requests. The process exits after 60 idle seconds.
* `thunar --kanso-chooser` opens a standalone Save As dialog for development
  and prints the chosen file URI on acceptance. It writes no file.
  Ordinary Thunar startup and file manager registration are unchanged.

## Selection behavior

* `OpenFile` supports files, directories and multiple selections. For
  sandboxed apps, opening is read-only unless the user allows editing.
  The desktop portal handles document export and permissions.
* `SaveFile` accepts a suggested name or file, selects the stem for
  editing and asks before replacement. Search is limited to the displayed
  folder so that a match always refers to the shown save destination.
* `SaveFiles` selects a directory and generates distinct names in request
  order, including for collisions within one batch.
* File types, active filters, choices and action labels come from the
  caller. Accepted destinations must resolve to local file URIs, including
  accessible GVfs mounts. The calling application writes the files.

## Verification

Run `make lint-strict` for packaging, configuration and migration checks.
Run `scripts/tests/test-thunar-chooser.py` on Kanso with the installed
package or pass a built Thunar binary as its only argument. The script
starts a private session with headless Wayfire, AT-SPI and the real desktop
portal. It verifies parenting, live Places and highlight updates, filename
preservation, filters and choices, search, replacement, directory creation,
multi-selection, batch collisions and independent cancellation.

For visual checks, use an isolated session in both Kanso themes. Check
Details, Icons and Compact, navigate to a bookmark, and verify that the
same folder highlights appear in a normal Thunar window and the chooser.
