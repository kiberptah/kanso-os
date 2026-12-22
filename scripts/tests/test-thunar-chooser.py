#!/usr/bin/env python3
"""Exercise the actual Thunar chooser via the desktop portal on headless Wayfire.

Usage: scripts/tests/test-thunar-chooser.py [path-to-thunar]
Requires Kanso's Wayfire, xdg-desktop-portal, python-gobject, AT-SPI and grim.
"""

from collections import Counter
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time
from urllib.parse import unquote


ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if len(sys.argv) > 2:
        raise SystemExit(__doc__)
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "60", sys.executable, *sys.argv,
        ]))

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

PORTAL = "org.freedesktop.portal.Desktop"
BACKEND = "org.freedesktop.impl.portal.desktop.kanso"
OBJECT = "/org/freedesktop/portal/desktop"
REQUEST = "org.freedesktop.portal.Request"
V = GLib.Variant
children = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]


def wayfire(method, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


def views():
    return {v["title"]: v for v in wayfire("window-rules/list-views") if v["mapped"]}


def launch(*argv, log=None, **env):
    process = subprocess.Popen(argv, env={**os.environ, **env}, cwd=Path.home(), stdout=log, stderr=log)
    children.append(process)


def wait_for(what, condition):
    context = GLib.MainContext.default()
    timeout = time.monotonic() + 7
    while time.monotonic() < timeout:
        for proc in children:
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args[0]} exited with {proc.returncode} during {what}")
        while context.iteration(False):
            pass
        if result := condition():
            return result
        time.sleep(0.03)
    raise RuntimeError(f"Timed out waiting for {what}")


def start_session(thunar, *, with_settings=False):
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        shutil.copytree(skel / folder, config / folder)
    wayfire = RUNTIME / "wayfire.ini"
    wayfire.write_text("""[core]
plugins = autostart ipc ipc-rules stipc grid
xwayland = false
[grid]
type = none
[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""")
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as log:
        launch("wayfire", "-c", wayfire, log=log, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
               WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"))
        try:
            wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)
        except RuntimeError:
            log.seek(0)
            print(log.read()[-2048:], file=sys.stderr)
            raise
    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()

    # Start the registry directly on our disposable bus. Its normal service
    # activation requires a user systemd instance, which is outside the test.
    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    def has_owner(name):
        wait_for(name, lambda: bus.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "NameHasOwner", V("(s)", (name,)), None, Gio.DBusCallFlags.NONE, 1500)[0])

    has_owner("org.a11y.atspi.Registry")
    Atspi.init()
    launch(thunar, "--kanso-portal", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    has_owner(BACKEND)
    # GTK3 portal clients also read their desktop settings through the broker.
    if with_settings:
        launch("/usr/lib/xdg-desktop-portal-gtk")
        has_owner("org.freedesktop.impl.portal.desktop.gtk")
        shutil.copy("/usr/share/xdg-desktop-portal/portals/gtk.portal", RUNTIME)
    # Prefer this checkout's chooser, even before installation.
    shutil.copy(ROOT / "packages/thunar/kanso.portal", RUNTIME)
    shutil.copy(skel / "xdg-desktop-portal/portals.conf", RUNTIME)
    launch(os.environ.get("KANSO_TEST_PORTAL", "/usr/lib/xdg-desktop-portal"),
           XDG_DESKTOP_PORTAL_DIR=str(RUNTIME))
    has_owner(PORTAL)
    return bus


def find(root, name, role=None):
    if role == Atspi.Role.TEXT and root.get_role() == role:
        if root.get_state_set().contains(Atspi.StateType.SHOWING) and Atspi.Text.get_text(root, 0, -1) == name:
            return root
    elif (role is None or root.get_role() == role) and (name is None or root.get_name() == name):
        return root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child and (match := find(child, name, role)):
            return match
    return None


def click(window, name, role=Atspi.Role.BUTTON):
    item = wait_for(name, lambda: find(window, name, role))
    assert Atspi.Action.do_action(item, 0), name


def bounds(item):
    return Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW)


def check_action_layout(window, search_entry):
    # Search replaces the breadcrumbs in the same slot. Compare positions
    # within the window so compositor placement and scaling do not matter.
    search = bounds(find(window, "Search", Atspi.Role.TOGGLE_BUTTON))
    location = bounds(search_entry)
    assert location.x + location.width <= search.x, "Search should follow the path"
    create, cancel, confirm = (bounds(find(window, name, Atspi.Role.BUTTON))
                               for name in ("New Folder", "Cancel", "Confirm"))
    assert search.y < create.y == cancel.y == confirm.y, "New Folder belongs in the footer"
    assert create.x < cancel.x < confirm.x, "Unexpected footer button order"


def test_parent(desktop):
    # Enable portals only in this client. GTK exports a real xdg-foreign
    # handle, allowing us to verify the parent as seen by the compositor.
    os.environ["GTK_USE_PORTAL"] = "1"
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk

    parent = Gtk.Window(title="Kanso caller")
    parent.show()
    wait_for("parent mapped", lambda: "Kanso caller" in views())
    chooser = Gtk.FileChooserNative.new("Wayland parent test", parent, Gtk.FileChooserAction.SAVE, "_Store", None)
    chooser.set_current_name("Report.txt")
    replies = []
    chooser.connect("response", lambda _, response: replies.append(response))
    chooser.show()

    def grouped():
        mapped = views()
        return mapped.get("Wayland parent test", {}).get("parent") == mapped["Kanso caller"]["id"]

    wait_for("Wayland parent", grouped)
    click(desktop, "Cancel")
    assert wait_for("GtkFileChooserNative response", lambda: replies)[0] == Gtk.ResponseType.CANCEL
    chooser.destroy()

    # Like the launcher, GTK3 supplies only current_file when preselecting.
    folder = Path.home() / "Icon collection"
    folder.mkdir()
    image = folder / "current icon.svg"
    image.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"/>')
    (folder / "another.svg").write_bytes(image.read_bytes())
    chooser = Gtk.FileChooserNative.new("Icon test", parent, Gtk.FileChooserAction.OPEN, "_Choose", None)
    images = Gtk.FileFilter()
    images.set_name("Images")
    images.add_pixbuf_formats()
    chooser.add_filter(images)
    chooser.set_modal(True)
    chooser.set_filename(str(image))
    replies.clear()
    chooser.connect("response", lambda _, response: replies.append(response))
    chooser.show()
    window = wait_for("Thunar icon chooser", lambda: find(desktop, "Icon test"))
    wait_for("native footer", lambda: find(window, "New Folder", Atspi.Role.BUTTON))
    wait_for("current icon", lambda: find(window, image.name, Atspi.Role.TABLE_CELL))
    assert not replies
    click(window, "Choose")
    assert wait_for("icon confirmation", lambda: replies)[0] == Gtk.ResponseType.ACCEPT
    assert chooser.get_filename() == str(image)
    chooser.destroy()
    parent.destroy()


def popup(window):
    return find(window.get_parent(), "", Atspi.Role.WINDOW)


def point_at(window, target, blank=False):
    # AT-SPI positions are relative to the GTK surface, including its shadow.
    title = window.get_name()
    view = wait_for("mapped chooser", lambda: views().get(title))
    origin = view["base-geometry"]
    area = bounds(target)
    # A Places row can expose a zero-width icon cell before its text.
    if not area.width:
        area = bounds(target.get_parent())
    x = origin["x"] + area.x + area.width / 2
    y = origin["y"] + area.y + (area.height - 16 if blank else area.height / 2)
    wayfire("stipc/move_cursor", x=x, y=y)


def right_click(window, target, blank=False):
    point_at(window, target, blank)
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="full")
    return wait_for("context menu", lambda: popup(window))


def left_click(window, target):
    point_at(window, target)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")


def save_here(window, name):
    row = wait_for(name, lambda: find(window, name, Atspi.Role.TABLE_CELL))
    menu = right_click(window, row)
    item = find(menu, "Save Here", Atspi.Role.MENU_ITEM)
    assert item and item.get_index_in_parent() == 0, "Save Here should be first"
    assert item.get_parent().get_child_at_index(1).get_role() == Atspi.Role.SEPARATOR
    assert Atspi.Action.do_action(item, 0)


def test_properties(window, name):
    row = wait_for(name, lambda: find(window, name, Atspi.Role.TABLE_CELL))
    click(right_click(window, row), "Properties...", Atspi.Role.MENU_ITEM)
    title = f"{name} - Properties"
    dialog = wait_for(title, lambda: find(window.get_parent(), title, Atspi.Role.DIALOG))
    # AT-SPI actions can bypass GTK's input grab. Send actual pointer clicks.
    tab = wait_for("Highlight tab", lambda: find(dialog, "Highlight", Atspi.Role.PAGE_TAB))
    left_click(dialog, tab)
    wait_for("click in Properties", lambda: tab.get_state_set().contains(Atspi.StateType.SELECTED))
    left_click(dialog, find(dialog, "Close", Atspi.Role.BUTTON))
    wait_for("Properties closed", lambda: title not in views())


def press(*keys):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def expect_view(window, name):
    wait_for(name, lambda: find(window, name, Atspi.Role.DIRECTORY_PANE))


def last_view():
    return subprocess.check_output(["xfconf-query", "-c", "thunar", "-p", "/last-view"], text=True).strip()


def test_saved_views(ask, confirm, child):
    # No file manager is running. An explicit default wins over Last Active
    # View, and entering a folder with its own view takes precedence over both.
    def set_pref(key, value, kind="string"):
        subprocess.run(["xfconf-query", "-c", "thunar", "-p", key, "-n", "-t", kind, "-s", value], check=True)

    set_pref("/last-view", "ThunarIconView")
    handle, window = ask("SaveFile", "LastActive", current_name=V("s", "draft.txt"))
    expect_view(window, "Icon view")
    confirm(handle, window)

    set_pref("/default-view", "ThunarDetailsView")
    set_pref("/misc-directory-specific-settings", "true", "bool")
    subprocess.run(["gio", "set", child, "metadata::thunar-view-type", "ThunarCompactView"], check=True)
    handle, window = ask("SaveFile", "FolderView", current_name=V("s", "draft.txt"))
    expect_view(window, "Details view")
    left_click(window, find(window, "Renamed samples", Atspi.Role.TABLE_CELL))
    expect_view(window, "Compact view")
    press("KEY_LEFTCTRL", "KEY_1")
    expect_view(window, "Icon view")
    assert confirm(handle, window)["uris"] == [(child / "draft.txt").as_uri()]
    attr = "metadata::thunar-view-type"
    info = Gio.File.new_for_path(str(child)).query_info(attr, Gio.FileQueryInfoFlags.NONE)
    assert info.get_attribute_string(attr) == "ThunarCompactView", "Save changed the folder's view"
    assert last_view() == "ThunarIconView", "Save changed Thunar's last view"
    set_pref("/misc-directory-specific-settings", "false", "bool")
    set_pref("/default-view", "void")
    set_pref("/last-view", "ThunarDetailsView")


def test_open_tabs(ask, confirm, thunar_window, child):
    # Leave Projects in Details while the active Samples tab sets Last Active
    # View to Icons. Save must match the right tab in each directory.
    tabs = find(thunar_window, None, Atspi.Role.PAGE_TAB_LIST)
    press("KEY_LEFTCTRL", "KEY_T")
    wait_for("second Thunar tab", lambda: tabs.get_child_count() == 2)
    left_click(thunar_window, find(thunar_window, "Renamed samples", Atspi.Role.TABLE_CELL))
    wait_for("Samples in Thunar", lambda: views().get("Samples - Thunar"))
    press("KEY_LEFTCTRL", "KEY_1")
    wait_for("icons in the second tab", lambda: last_view() == "ThunarIconView")
    handle, window = ask("SaveFile", "OpenTabs", current_name=V("s", "draft.txt"))
    expect_view(window, "Details view")
    left_click(window, find(window, "Renamed samples", Atspi.Role.TABLE_CELL))
    expect_view(window, "Icon view")
    press("KEY_LEFTCTRL", "KEY_3")
    expect_view(window, "Compact view")
    assert confirm(handle, window)["uris"] == [(child / "draft.txt").as_uri()]
    assert last_view() == "ThunarIconView", "A view switch in Save leaked into Thunar"


def test_list_bottom(window, last):
    # Leave only a few rows visible, as in a small Save dialog.
    view = wait_for("mapped list", lambda: views().get(window.get_name()))
    geometry = dict(x=120, y=100, width=720, height=390)
    wayfire("window-rules/configure-view", id=view["id"], geometry=geometry)
    table = last
    while table.get_role() == Atspi.Role.TABLE_CELL:
        table = table.get_parent()
    wait_for("small list", lambda: 0 < bounds(table).height < 320)
    pane = table.get_parent()
    bar = next(item for item in (pane.get_child_at_index(i) for i in range(pane.get_child_count()))
               if item.get_role() == Atspi.Role.SCROLL_BAR and item.get_state_set().contains(Atspi.StateType.VERTICAL))
    end = wait_for("scrollable list", lambda: Atspi.Value.get_maximum_value(bar))
    Atspi.Value.set_current_value(bar, end)

    def gap():
        area, row = bounds(table), bounds(last)
        return area.y <= row.y and area.y + area.height - row.y - row.height >= 32

    wait_for("background below the last row", gap)
    height = bounds(table).height
    geometry["height"] += 40
    wayfire("window-rules/configure-view", id=view["id"], geometry=geometry)
    wait_for("resized list at the bottom", lambda: bounds(table).height > height and gap())
    for target, blank, command in ((last, False, "Rename..."), (table, True, "Create Folder...")):
        menu = right_click(window, target, blank)
        assert not find(menu, "Save Here"), "Save Here requires a folder"
        assert find(menu, command), f"Missing {command} at the bottom of the list"
        assert bool(find(menu, "Arrange Items")) == blank
        for state in (True, False):
            wayfire("stipc/feed_key", key="KEY_ESC", state=state)
        wait_for("menu dismissed", lambda: not popup(window))


def test_context_and_preview(window, child):
    # This request has no file filters or choices. There must be no view combo.
    assert not find(window, None, Atspi.Role.COMBO_BOX)

    def check_menu(target, *commands, blank=False, activate=None):
        menu = right_click(window, target, blank)
        assert not find(menu, "Save Here"), "Open requests must not offer Save Here"
        for command in commands:
            assert find(menu, command), f"Missing context action {command}"
        if activate:
            click(menu, activate, Atspi.Role.MENU_ITEM)
        else:
            for state in (True, False):
                wayfire("stipc/feed_key", key="KEY_ESC", state=state)
        wait_for("context menu dismissed", lambda: not popup(window))

    file = wait_for("file row", lambda: find(window, "notes.txt", Atspi.Role.TABLE_CELL))
    table = file
    while table.get_role() == Atspi.Role.TABLE_CELL:
        table = table.get_parent()
    check_menu(table, "Create Folder...", "Arrange Items", "View", blank=True)
    check_menu(find(window, "Project samples", Atspi.Role.TABLE_CELL), "Rename Shortcut", "Remove Shortcut")
    check_menu(find(window, child.parent.name, Atspi.Role.TOGGLE_BUTTON), "Copy", "Properties...")
    check_menu(find(window, "report.txt", Atspi.Role.TABLE_CELL), activate="Copy")
    check_menu(find(window, child.name, Atspi.Role.TABLE_CELL), "Rename...", activate="Paste Into Folder")
    copied = child / "report.txt"
    contents = (child.parent / "report.txt").read_bytes()
    wait_for("paste from context menu", lambda: copied.is_file() and copied.read_bytes() == contents)
    check_menu(file, "Cut", "Copy", "Rename...", "Properties...")

    def preview():
        return find(window, "Test", Atspi.Role.TEXT)

    assert not preview(), "Unexpected standalone preview before maximize"
    view_id = views()[window.get_name()]["id"]
    wayfire("grid/slot_c", id=view_id)
    text = wait_for("text file preview", preview)
    listing = bounds(table)
    assert bounds(text).x >= listing.x + listing.width, "Preview should be right of the file list"
    wayfire("grid/restore", id=view_id)
    wait_for("standalone preview hidden after restore", lambda: not preview())


def test_highlight(folder):
    # Measure an actual rendered row, without assuming its geometry or opacity.
    # This compositor and all its windows belong to the isolated session.
    def magenta():
        rgb = subprocess.check_output(["grim", "-t", "ppm", "-"]).split(b"\n", 3)[3]
        counts = Counter(zip(rgb[::3], rgb[1::3], rgb[2::3]))
        return sum(n for (r, g, b), n in counts.items() if min(r, b) > g + 20)

    key = "metadata::thunar-highlight-color-background"
    before = magenta()
    subprocess.run(["gio", "set", folder, key, "#ff00ff"], check=True)
    wait_for("live folder highlight", lambda: magenta() > before + 500)
    subprocess.run(["gio", "set", "-t", "unset", folder, key], check=True)
    wait_for("live folder highlight reset", lambda: magenta() < before + 500)


def trashed_for(original_path):
    """Return list of (files_entry, info_entry) in XDG Trash matching original_path."""
    trash_dir = Path(os.environ["XDG_DATA_HOME"]) / "Trash"
    info_dir = trash_dir / "info"
    files_dir = trash_dir / "files"
    if not info_dir.is_dir():
        return []
    matches = []
    target = str(original_path)
    for info in sorted(info_dir.glob("*.trashinfo")):
        for line in info.read_text(encoding="utf-8").splitlines():
            if line.startswith("Path="):
                recorded = unquote(line.split("=", 1)[1])
                if recorded == target:
                    data_file = files_dir / info.name[: -len(".trashinfo")]
                    if data_file.exists():
                        matches.append((data_file, info))
                break
    return matches


def run():
    thunar = Path(sys.argv[1]).absolute() if len(sys.argv) == 2 else "thunar"
    bus = start_session(thunar)
    desktop = Atspi.get_desktop(0)
    responses = {}

    def receive(_bus, _name, path, _iface, _signal, args):
        responses[path] = args.unpack()

    bus.signal_subscribe(PORTAL, REQUEST, "Response", None, None, Gio.DBusSignalFlags.NONE, receive)
    test_parent(desktop)
    folder = Path.home() / "Projects"
    child = folder / "Samples"
    child.mkdir(parents=True)
    for name in ("notes.txt", "report.txt", "image.png"):
        (folder / name).write_text("Test")
    bookmarks = Path(os.environ["XDG_CONFIG_HOME"]) / "gtk-3.0/bookmarks"
    bookmarks.write_text(f"{child.as_uri()} Project samples\n")

    def ask(method, title, **options):
        options.update(handle_token=V("s", title), current_folder=V("ay", os.fsencode(folder) + b"\0"),
                       accept_label=V("s", "_Confirm"))
        request, = bus.call_sync(PORTAL, OBJECT, "org.freedesktop.portal.FileChooser", method,
                                 V("(ssa{sv})", ("", title, options)), None, Gio.DBusCallFlags.NONE, 3000)
        return request, wait_for(title, lambda: find(desktop, title))

    def confirm(request, window):
        click(window, "Confirm")
        code, result = wait_for(request, lambda: responses.get(request))
        assert code == 0, (code, result)
        return result

    handle, window = ask("OpenFile", "Browse")
    test_context_and_preview(window, child)
    assert handle not in responses, "A right-click must not approve or cancel a portal request"
    # Keyboard focus follows the file menu even if Places had focus earlier.
    press("KEY_ENTER")
    code, result = wait_for("Enter after a context menu", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "notes.txt").as_uri()], result

    handle, window = ask("SaveFile", "Inspect", current_name=V("s", "draft.txt"), modal=V("b", True))
    test_properties(window, "notes.txt")
    test_properties(window, child.name)
    assert handle not in responses
    left_click(window, find(window, "Cancel", Atspi.Role.BUTTON))
    assert wait_for("Save accepts clicks after Properties", lambda: responses.get(handle))[0] == 1

    # Clicking Save (or activating the filename entry) when a folder is selected
    # must save directly in the currently open folder instead of opening that
    # folder, including when a nested folder is selected in Search results.
    def select_row(window, name):
        cell = wait_for(name, lambda: find(window, name, Atspi.Role.TABLE_CELL))
        _, row_idx, _ = Atspi.TableCell.get_position(cell)
        table = cell
        while table.get_role() == Atspi.Role.TABLE_CELL:
            table = table.get_parent()
        left_click(window, cell)
        wait_for(f"{name} selected", lambda: Atspi.Table.is_row_selected(table, row_idx))
        return cell

    handle, window = ask("SaveFile", "SaveSelectedFolder", current_name=V("s", "draft.txt"))
    select_row(window, child.name)
    left_click(window, find(window, "Confirm", Atspi.Role.BUTTON))
    code, result = wait_for("save button with folder selected", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "draft.txt").as_uri()], result

    handle, window = ask("SaveFile", "SaveNameEnterSelectedFolder", current_name=V("s", "draft.txt"))
    select_row(window, child.name)
    entry = wait_for("name entry", lambda: find(window, "draft.txt", Atspi.Role.TEXT))
    left_click(window, entry)
    wait_for("name entry focused", lambda: entry.get_state_set().contains(Atspi.StateType.FOCUSED))
    press("KEY_ENTER")
    code, result = wait_for("name entry Enter with folder selected", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "draft.txt").as_uri()], result

    nested = child / "NestedFolder"
    nested.mkdir()
    try:
        handle, window = ask("SaveFile", "SaveSearchSelectedFolder", current_name=V("s", "draft.txt"))
        press("KEY_LEFTCTRL", "KEY_F")
        search = wait_for("search entry for folder", lambda: find(window, "Search: ", Atspi.Role.TEXT))
        assert Atspi.EditableText.set_text_contents(search, "Search: NestedFolder")
        select_row(window, nested.name)
        left_click(window, find(window, "Confirm", Atspi.Role.BUTTON))
        code, result = wait_for("save button with search folder selected", lambda: responses.get(handle))
        assert code == 0 and result["uris"] == [(folder / "draft.txt").as_uri()], result
    finally:
        nested.rmdir()

    # OpenFile (file mode) still navigates into a selected folder when clicking Open.
    handle, window = ask("OpenFile", "OpenSelectedFolder")
    select_row(window, child.name)
    left_click(window, find(window, "Confirm", Atspi.Role.BUTTON))
    wait_for("Open button entered selected folder", lambda: find(window, child.name, Atspi.Role.TOGGLE_BUTTON))
    assert handle not in responses
    click(window, "Cancel")
    assert wait_for("cancel OpenSelectedFolder", lambda: responses.get(handle))[0] == 1

    # Enter opens an explicitly selected folder, then saves in the displayed
    # directory without requiring a click back in the filename entry.
    for route in ("Folder", "Places", "Parent"):
        handle, window = ask("SaveFile", "Enter" + route, current_name=V("s", "draft.txt"))
        row = "Project samples" if route == "Places" else child.name
        left_click(window, wait_for(row, lambda: find(window, row, Atspi.Role.TABLE_CELL)))
        if route != "Places":
            press("KEY_ENTER")
        wait_for("entered folder", lambda: find(window, child.name, Atspi.Role.TOGGLE_BUTTON))
        if route == "Parent":
            click(window, folder.name, Atspi.Role.TOGGLE_BUTTON)
            wait_for("parent listing", lambda: find(window, "notes.txt", Atspi.Role.TABLE_CELL))
        assert handle not in responses
        press("KEY_KPENTER" if route == "Places" else "KEY_ENTER")
        code, result = wait_for("save after " + route, lambda: responses.get(handle))
        target = folder if route == "Parent" else child
        assert code == 0 and result["uris"] == [(target / "draft.txt").as_uri()], result

    filters = [("Images", [(0, "*.png")]), ("Text", [(0, "*.txt")])]
    handle, window = ask("SaveFile", "SaveHere", current_name=V("s", "draft.txt"),
                         current_filter=V("(sa(us))", filters[1]))
    entry = wait_for("name entry", lambda: find(window, "draft.txt", Atspi.Role.TEXT))
    assert Atspi.EditableText.set_text_contents(entry, "../draft.txt")
    save_here(window, child.name)
    wait_for("Save Here validates names", lambda: find(window, "Enter a file name without slashes."))
    assert handle not in responses
    assert Atspi.EditableText.set_text_contents(entry, "Résumé 1.txt")
    save_here(window, child.name)
    code, result = wait_for("save in clicked folder", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(child / "Résumé 1.txt").as_uri()], result
    assert result["current_filter"] == filters[1], result
    assert not (child / "Résumé 1.txt").exists()

    # Both folders contain report.txt. The prompt must name the clicked one,
    # default to Save as New on Enter, and move the replaced file to Trash on Replace.
    handle, window = ask("SaveFile", "SaveHereDefaultNew", current_name=V("s", "report.txt"))
    save_here(window, "Project samples")
    wait_for("Save Here conflict prompt", lambda: find(desktop,
             f"Save as “report 2.txt”, or replace “{child / 'report.txt'}” (the existing file will be moved to the Trash)."))
    save_new_btn = wait_for("Save as New focused", lambda: find(desktop, "Save as New", Atspi.Role.PUSH_BUTTON))
    wait_for("Save as New has focus", lambda: save_new_btn.get_state_set().contains(Atspi.StateType.FOCUSED))
    assert handle not in responses
    press("KEY_ENTER")
    code, result = wait_for("Save Here Enter saves as new", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(child / "report 2.txt").as_uri()], result
    assert (child / "report.txt").is_file(), "Save as New must not touch existing file"
    assert not trashed_for(child / "report.txt"), "Save as New must not trash existing file"

    (child / "report.txt").write_text("Old Child Report")
    handle, window = ask("SaveFile", "SaveHereReplace", current_name=V("s", "report.txt"))
    save_here(window, "Project samples")
    wait_for("Save Here overwrite destination", lambda: find(desktop,
             f"Save as “report 2.txt”, or replace “{child / 'report.txt'}” (the existing file will be moved to the Trash)."))
    assert handle not in responses
    click(desktop, "Replace")
    code, result = wait_for("Save Here replacement", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(child / "report.txt").as_uri()], result
    assert not (child / "report.txt").exists(), "Replace must move existing file out before caller writes"
    trashed = trashed_for(child / "report.txt")
    assert trashed and trashed[-1][0].read_text() == "Old Child Report", trashed
    assert (folder / "report.txt").is_file(), "Other folder's report.txt must stay untouched"

    handle, window = ask("SaveFile", "Report", current_name=V("s", "Example.txt"),
                         filters=V("a(sa(us))", filters), current_filter=V("(sa(us))", filters[1]),
                         choices=V("a(ssa(ss)s)", [
                             ("charset", "Charset", [("u", "Unicode"), ("a", "ASCII")], "a"),
                             ("archive", "Archive", [], "false")]))
    wait_for("text file", lambda: find(window, "notes.txt"))
    assert not find(window, "image.png"), "wrong file filter"
    entry = wait_for("suggested name", lambda: find(window, "Example.txt", Atspi.Role.TEXT))
    assert Atspi.EditableText.set_text_contents(entry, "Résumé 1.txt")
    wait_for("Places", lambda: find(window, "Project samples"))
    bookmarks.write_text(f"{child.as_uri()} Renamed samples\n")
    wait_for("updated bookmark", lambda: find(window, "Renamed samples"))
    test_highlight(child)
    assert Atspi.Action.do_action(find(window, "Archive"), 0)
    result = confirm(handle, window)
    assert result["uris"] == [(folder / "Résumé 1.txt").as_uri()], result
    assert dict(result["choices"]) == {"charset": "a", "archive": "true"}, result
    assert result["current_filter"] == filters[1], result
    assert not (folder / "Résumé 1.txt").exists()

    # In Save As, typing outside editable controls edits the filename instead of
    # opening GTK/Exo type-ahead search, while Ctrl+F and the Search button use
    # Thunar's own recursive search.
    (child / "other-notes.txt").write_text("Nested")
    handle, window = ask("SaveFile", "Overwrite", current_file=V("ay", os.fsencode(folder / "notes.txt") + b"\0"))
    wait_for("unfiltered view", lambda: find(window, "report.txt"))

    # Clicking a file row focuses the listing and copies its name; typing
    # without clicking Name must replace its stem without a type-ahead popup.
    left_click(window, find(window, "report.txt", Atspi.Role.TABLE_CELL))
    wait_for("selected file name", lambda: find(window, "report.txt", Atspi.Role.TEXT))
    for key in ("KEY_D", "KEY_R", "KEY_A", "KEY_F", "KEY_T"):
        press(key)
    wait_for("unfocused typing in Details renames file", lambda: find(window, "draft.txt", Atspi.Role.TEXT))
    assert not popup(window), "Typing without focus must not open type-ahead search"

    # Unfocused typing also renames in Icon view without ExoIconView type-ahead.
    press("KEY_LEFTCTRL", "KEY_1")
    icon_pane = wait_for("Icon view", lambda: find(window, "Icon view", Atspi.Role.DIRECTORY_PANE))
    left_click(window, icon_pane)
    for key in ("KEY_N", "KEY_O", "KEY_T", "KEY_E", "KEY_S"):
        press(key)
    wait_for("unfocused typing in Icon view renames file", lambda: find(window, "notes.txt", Atspi.Role.TEXT))
    assert not popup(window), "Typing without focus in Icon view must not open type-ahead search"
    press("KEY_LEFTCTRL", "KEY_2")
    wait_for("Details view restored", lambda: find(window, "Details view", Atspi.Role.DIRECTORY_PANE))

    # Ctrl+F invokes Thunar's recursive search even while Name has focus, lets
    # typed characters enter the search bar, and toggles off on a second Ctrl+F.
    press("KEY_LEFTCTRL", "KEY_F")
    search = wait_for("Ctrl+F search entry", lambda: find(window, "Search: ", Atspi.Role.TEXT))
    check_action_layout(window, search)
    for key in ("KEY_N", "KEY_O", "KEY_T", "KEY_E", "KEY_S"):
        press(key)
    wait_for("Ctrl+F recursive save search", lambda: (
        find(window, "notes.txt", Atspi.Role.TABLE_CELL)
        and find(window, "other-notes.txt", Atspi.Role.TABLE_CELL)
        and not find(window, "report.txt")
    ))
    press("KEY_LEFTCTRL", "KEY_F")
    wait_for("Ctrl+F closes search", lambda: find(window, "report.txt", Atspi.Role.TABLE_CELL))

    # The toolbar Search toggle button invokes the same recursive search.
    click(window, "Search", Atspi.Role.TOGGLE_BUTTON)
    search = wait_for("button search entry", lambda: find(window, "Search: ", Atspi.Role.TEXT))
    assert Atspi.EditableText.set_text_contents(search, "Search: NOTES")
    wait_for("button recursive save search", lambda: (
        find(window, "notes.txt", Atspi.Role.TABLE_CELL)
        and find(window, "other-notes.txt", Atspi.Role.TABLE_CELL)
        and not find(window, "report.txt")
    ))
    click(window, "Confirm")
    wait_for("overwrite destination", lambda: find(desktop,
             f"Save as “notes 2.txt”, or replace “{folder / 'notes.txt'}” (the existing file will be moved to the Trash)."))
    save_new_btn = wait_for("Save as New button", lambda: find(desktop, "Save as New", Atspi.Role.PUSH_BUTTON))
    wait_for("Save as New focused by default", lambda: save_new_btn.get_state_set().contains(Atspi.StateType.FOCUSED))
    click(desktop, "Replace")
    code, result = wait_for("overwrite confirmation", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "notes.txt").as_uri()], result
    assert not (folder / "notes.txt").exists(), "Replace must move existing notes.txt to Trash"
    trashed_notes = trashed_for(folder / "notes.txt")
    assert trashed_notes and trashed_notes[-1][0].read_text() == "Test", trashed_notes
    # Simulate the calling application writing the replacement file.
    (folder / "notes.txt").write_text("Test")

    # Pressing Enter on a Save As collision saves safely as an incremented new file
    # ("notes 2.txt", then "notes 3.txt" once "notes 2.txt" exists) without overwriting.
    handle, window = ask("SaveFile", "SaveNewEnter1", current_name=V("s", "notes.txt"))
    click(window, "Confirm")
    wait_for("conflict prompt for notes 2", lambda: find(desktop,
             f"Save as “notes 2.txt”, or replace “{folder / 'notes.txt'}” (the existing file will be moved to the Trash)."))
    press("KEY_ENTER")
    code, result = wait_for("Enter saves notes 2.txt", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "notes 2.txt").as_uri()], result
    (folder / "notes 2.txt").write_text("Second")
    handle, window = ask("SaveFile", "SaveNewEnter2", current_name=V("s", "notes.txt"))
    click(window, "Confirm")
    wait_for("conflict prompt for notes 3", lambda: find(desktop,
             f"Save as “notes 3.txt”, or replace “{folder / 'notes.txt'}” (the existing file will be moved to the Trash)."))
    press("KEY_ENTER")
    code, result = wait_for("Enter saves notes 3.txt", lambda: responses.get(handle))
    assert code == 0 and result["uris"] == [(folder / "notes 3.txt").as_uri()], result
    (folder / "notes 2.txt").unlink()

    handle, window = ask("SaveFile", "CreateFolder", current_name=V("s", "draft.txt"))
    entry = wait_for("name entry", lambda: find(window, "draft.txt", Atspi.Role.TEXT))
    assert Atspi.EditableText.set_text_contents(entry, "../draft.txt")
    click(window, "Confirm")
    wait_for("invalid name error", lambda: find(window, "Enter a file name without slashes."))
    assert handle not in responses
    assert Atspi.EditableText.set_text_contents(entry, "Draft.txt")
    click(window, "New Folder")
    dialog = wait_for("new folder dialog", lambda: find(desktop, "New Folder", Atspi.Role.DIALOG))
    assert Atspi.EditableText.set_text_contents(find(dialog, "", Atspi.Role.TEXT), "Drafts")
    click(dialog, "Create")
    wait_for("new directory", lambda: (folder / "Drafts").is_dir())
    assert confirm(handle, window)["uris"] == [(folder / "Drafts/Draft.txt").as_uri()]

    # A caller may specify one filter without supplying a list of alternatives.
    handle, window = ask("OpenFile", "Multiple", multiple=V("b", True),
                         current_filter=V("(sa(us))", filters[1]))
    for i, name in enumerate(("notes.txt", "report.txt")):
        cell = wait_for(name, lambda: find(window, name, Atspi.Role.TABLE_CELL))
        _, row, _ = Atspi.TableCell.get_position(cell)
        while cell.get_role() == Atspi.Role.TABLE_CELL:
            cell = cell.get_parent()
        if i == 0:
            Atspi.Selection.clear_selection(cell)
        assert Atspi.Table.add_row_selection(cell, row)
    assert not find(window, "image.png")
    result = confirm(handle, window)
    assert result["current_filter"] == filters[1], result
    assert sorted(result["uris"]) == [(folder / f).as_uri() for f in ("notes.txt", "report.txt")], result

    handle, window = ask("OpenFile", "Directory", directory=V("b", True))
    wait_for("folder", lambda: find(window, child.name))
    assert not find(window, "notes.txt")
    assert confirm(handle, window)["uris"] == [folder.as_uri()]

    handle, window = ask("SaveFiles", "Batch", files=V("aay", [b"notes.txt\0"] * 2))
    result = confirm(handle, window)
    names = [Gio.File.new_for_uri(uri).get_path() for uri in result["uris"]]
    assert names == [str(folder / f"notes ({n}).txt") for n in (1, 2)], result

    other, window = ask("SaveFile", "UserCancel")
    closed, closing = ask("OpenFile", "CallerClose")
    try:
        bus.call_sync(BACKEND, closed, "org.freedesktop.impl.portal.Request", "Close", None, None,
                      Gio.DBusCallFlags.NONE, 3000)
    except GLib.Error as exc:
        assert Gio.DBusError.get_remote_error(exc) == "org.freedesktop.DBus.Error.AccessDenied", exc
    else:
        raise AssertionError("Only the broker can directly close a backend request")
    # The caller can close a request while Thunar is in a nested menu loop.
    bookmark = wait_for("bookmark", lambda: find(closing, "Renamed samples", Atspi.Role.TABLE_CELL))
    right_click(closing, bookmark)
    bus.call_sync(PORTAL, closed, REQUEST, "Close", None, None, Gio.DBusCallFlags.NONE, 3000)
    wait_for("closed chooser", lambda: not find(desktop, "CallerClose"))
    wait_for("closed menu", lambda: not popup(window))
    click(window, "Cancel")
    assert wait_for("cancel", lambda: responses.get(other))[0] == 1
    assert closed not in responses, "Request.Close must not emit a Response"

    for i in range(40):
        (folder / f"sample-{i:02}.txt").touch()
    handle, window = ask("SaveFile", "FullList", current_name=V("s", "draft.txt"))
    last = wait_for("last row in Save", lambda: find(window, "sample-39.txt", Atspi.Role.TABLE_CELL))
    test_list_bottom(window, last)
    assert handle not in responses
    click(window, "Cancel")
    assert wait_for("close Save", lambda: responses.get(handle))[0] == 1
    test_saved_views(ask, confirm, child)
    launch(thunar, folder, NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    last = wait_for("last row in Thunar", lambda: find(desktop, "sample-39.txt", Atspi.Role.TABLE_CELL))
    window = last
    while window.get_parent().get_role() != Atspi.Role.APPLICATION:
        window = window.get_parent()
    test_list_bottom(window, last)
    test_open_tabs(ask, confirm, window, child)
    print("PASS: Thunar portal, folder views, Wayland parent, menus in full lists, preview, live bookmarks and highlights, save, open, batch and cancel.")


if __name__ == "__main__":
    try:
        run()
    finally:
        for proc in reversed(children):
            proc.terminate()
            proc.wait(timeout=3)
