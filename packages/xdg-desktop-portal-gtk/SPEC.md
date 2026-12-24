# GTK portal Open With

Keep the Arch backend interfaces and GTK fallback configuration. Scope Kanso
styles to AppChooser. The broker owns routing and launching. The chooser
returns a desktop ID or cancellation and never changes file associations.

Show the filename or URI on a single line with its middle elided and full
text on hover. Keep the actions visible while scrolling. Show a check on
the selected row and reserve its space on every row. Expanding the list
must keep the original size and selection. When no application can open the
file, show a Kanso empty state without any GNOME Software fallback, make
Cancel the default action, and offer "Find manually" to filter all installed
applications or browse for an executable file (creating a `NoDisplay=true`
desktop wrapper without changing file associations).

After makepkg, run this from the repository root with the absolute makepkg
source directory in `srcdir` and the five test applications installed.

```bash
scripts/run-isolated-session.py -- bash -eu -c '
  cd "$1"
  cc "$2/scripts/tests/portal-open-with.c" xdg-desktop-portal-gtk-*/src/appchooserrow.c \
    build/src/xdg-desktop-portal-gtk-resources.c -Ibuild -I"$(echo xdg-desktop-portal-gtk-*/src)" \
    -DGETTEXT_PACKAGE=\"xdg-desktop-portal-gtk\" $(pkg-config --cflags --libs gtk+-3.0 gio-unix-2.0) -o "$HOME/test"
  broadwayd :38 &
  sleep 0.3
  for theme in Kanso-a-dark Kanso-a; do
    GDK_BACKEND=broadway BROADWAY_DISPLAY=:38 GTK_THEME="$theme" "$HOME/test"
  done
' test "$srcdir" "$PWD"
```
