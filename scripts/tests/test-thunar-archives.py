#!/usr/bin/env python3
"""Verify the installed archive plugin and MIME handler under private Wayfire."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tarfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[2]


def main():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        return subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "GTK_USE_PORTAL=0", "timeout", "75", sys.executable, *sys.argv,
        ])
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-clipboard-image-paste.py"))
    desktop = ui["start_session"]()
    # A page change can invalidate an accessible between child enumeration
    # and reading its properties. Retry only vanished objects within the wait.
    def current(root, name=None, role=None):
        try:
            return original_find(root, name, role)
        except ui["GLib"].Error as error:
            if "does not exist" in str(error):
                return None
            raise

    original_find = ui["find"]
    ui["find"] = current
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    views = ui["views"]
    apps = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    apps.mkdir(parents=True, exist_ok=True)
    (apps / "test-reader.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Test Reader\n"
        f"Exec=/usr/bin/cp %f {Path.home()}/viewed\nMimeType=text/plain;\n")
    subprocess.run(["update-desktop-database", apps], check=True)
    subprocess.run(["gio", "mime", "text/plain", "test-reader.desktop"], check=True)
    folder = Path.home() / "Archive fixtures"
    folder.mkdir()
    source = folder / "Sample notes"
    source.mkdir()
    (source / "résumé.txt").write_bytes(b"original")
    archive = folder / "Sample notes.zip"
    _, window = ui["launch_thunar"]("/usr/bin/thunar", desktop, folder)

    check_space_warning(ui, desktop)
    check_background(ui, window, desktop)

    def activate(item):
        assert atspi.Action.do_action(item, 0)

    def menu_action(name, label):
        ui["focus_thunar"](window)
        menu = ui["selection_menu"](window, name)
        actions = {entry.get_name().rstrip(".…"): entry for entry in ui["find_all"](menu, atspi.Role.MENU_ITEM)}
        if name.endswith(".zip"):
            labels = list(actions)
            assert "Open Archive" in labels, labels
            start = labels.index("Open Archive")
            assert labels[start:start + 2] == ["Open Archive", "Extract Archive"], labels
            assert actions["Extract Archive"].get_name() == "Extract Archive..."
            assert not {"Extract Here", "Extract"} & actions.keys(), labels
            assert not {"Create Archive", "Compress to ZIP", "Test Archive", "Browse Archive", "Extract To"} & actions.keys(), labels
            assert not any(text.startswith("Extract to ") for text in labels), labels
        assert label in actions, list(actions)
        activate(actions[label])

    def click(label):
        activate(wait(label, lambda: find(desktop, label, atspi.Role.BUTTON)))

    menu_action(source.name, "Create Archive")
    wait("Kanso creation form", lambda: "Create Archive" in views())
    def ready():
        button = find(desktop, "Create", atspi.Role.BUTTON)
        return button and button.get_state_set().contains(atspi.StateType.SENSITIVE)

    wait("measurement", ready)
    click("Create")
    wait("ZIP output", archive.is_file)
    with zipfile.ZipFile(archive) as content:
        assert content.read("Sample notes/résumé.txt") == b"original"
    click("Done")
    wait("creation form closed", lambda: "Kanso Archives" not in views())
    original = archive.read_bytes()
    menu_action(source.name, "Create Archive")
    wait("second measurement", ready)
    click("Create")
    wait("conflict", lambda: find(desktop, "Save as New", atspi.Role.BUTTON))
    ui["press"]("KEY_ENTER")
    wait("numbered archive", (folder / "Sample notes 2.zip").is_file)
    assert archive.read_bytes() == original
    click("Done")
    wait("creation form closed", lambda: "Kanso Archives" not in views())
    menu_action(archive.name, "Extract Archive")
    wait("destination form", lambda: "Extract Archives" in views())
    ui["press"]("KEY_ESC")
    wait("cancel", lambda: "Extract Archives" not in views())
    assert not (folder / "Sample notes 2").exists()
    subprocess.run(["kanso-archives", "--extract-here", folder, archive], check=True)
    output = folder / "Sample notes 2/résumé.txt"
    wait("numbered folder", output.is_file)
    assert output.read_bytes() == (source / "résumé.txt").read_bytes()
    menu_action(source.name, "Compress to ZIP")
    quick = folder / "Sample notes 3.zip"
    wait("quick ZIP", quick.is_file)
    with zipfile.ZipFile(quick) as content:
        assert content.read("Sample notes/résumé.txt") == b"original"
    # Named extraction and testing remain available from the command line.
    subprocess.run(["kanso-archives", "--quick-extract", folder, quick], check=True)
    result = folder / "Sample notes 3/Sample notes/résumé.txt"
    wait("named extraction", result.is_file)
    assert result.read_bytes() == b"original"
    test = subprocess.Popen(["kanso-archives", "--quick-test", folder, quick],
                            env={**os.environ, "NO_AT_BRIDGE": "0"})
    wait("quick test", lambda: find(desktop, "✓  Integrity test passed.", atspi.Role.LABEL))
    ui["press"]("KEY_ESC")
    wait("test closed", lambda: "Test Archive" not in views())
    assert test.wait(timeout=8) == 0
    print("PASS Compress to ZIP, named extraction and integrity test")
    ui["focus_thunar"](window)
    cell = wait("archive cell", lambda: find(window, archive.name, atspi.Role.TABLE_CELL))
    area = atspi.Component.get_extents(cell, atspi.CoordType.WINDOW)
    _, origin = ui["view_origin"](window)
    ui["wayfire"]("stipc/move_cursor", x=origin["x"] + area.x + area.width / 2,
                  y=origin["y"] + area.y + area.height / 2)
    time.sleep(.2)
    for _ in range(2):
        ui["wayfire"]("stipc/feed_button", combo="BTN_LEFT", mode="full")
    extracted = folder / "Sample notes 4/résumé.txt"
    wait("double-click extraction", extracted.is_file)
    assert extracted.read_bytes() == b"original"
    assert archive.read_bytes() == original
    assert "Sample notes.zip" not in views()
    menu_action(archive.name, 'Open Archive')
    wait("Open Archive browser", lambda: "Sample notes.zip" in views())
    assert not (folder / "Sample notes 5").exists()
    ui["press"]("KEY_ESC")
    wait("browser closed", lambda: "Sample notes.zip" not in views())
    subprocess.Popen(["kanso-archives", archive], env={**os.environ, "NO_AT_BRIDGE": "0"})
    wait("explicit browser", lambda: "Sample notes.zip" in views())
    print("PASS Thunar creation, Save as New, cancellation, double-click extraction, archive menu order, Open Archive and explicit browsing")
    check_drag(ui, desktop, window, folder)


def check_space_warning(ui, desktop):
    """Exercise fast auto-extract failure without consuming the space."""
    folder = Path.home() / "space-test"
    folder.mkdir()
    # The sparse fixture must exceed the test filesystem capacity.
    stats = os.statvfs(folder)
    if stats.f_blocks * stats.f_frsize >= 64_000_000_000:
        print("SKIP low-space fixture needs an isolated filesystem smaller than 64 GB")
        return
    archive = folder / "Backup.tar"
    item = tarfile.TarInfo("backup.img")
    item.size = 64_000_000_000
    with archive.open("wb") as stream:
        stream.write(item.tobuf(format=tarfile.GNU_FORMAT))
        stream.seek(item.size, 1)
        stream.write(bytes(1024))
    wait, find, role = ui["wait_for"], ui["find"], ui["Atspi"].Role
    form = subprocess.Popen(["kanso-archives", "--extract-to", folder, archive],
                            env={**os.environ, "NO_AT_BRIDGE": "0"})
    frame = wait("extraction form", lambda: find(desktop, "Extract Archives", role.FRAME))

    def hint():
        return next((label.get_name() for label in ui["find_all"](frame, role.LABEL)
                     if "Not enough space" in label.get_name()), None)

    extract = find(frame, "Extract", role.BUTTON)

    def enabled():
        return extract.get_state_set().contains(ui["Atspi"].StateType.SENSITIVE)

    text = wait("inline space warning before extraction", hint)
    assert "64.0 GB needed" in " ".join(text.split()) and "free" in text, text
    wait("disable Extract when space is insufficient", lambda: not enabled())
    entry = find(frame, None, role.TEXT)
    assert ui["Atspi"].EditableText.set_text_contents(entry, "")
    wait("clear stale warning and allow unknown space", lambda: not hint() and enabled())
    assert ui["Atspi"].EditableText.set_text_contents(entry, str(folder))
    wait("restore warning on destination change", lambda: hint() and not enabled())
    # Switch filesystems under the same path without touching the entry.
    # This only queries available space. No extraction is started.
    other = os.statvfs("/usr")
    if other.f_bavail * other.f_frsize >= item.size:
        link = Path.home() / "destination"
        link.symlink_to(folder)
        assert ui["Atspi"].EditableText.set_text_contents(entry, str(link))
        wait("shortage at linked destination", lambda: hint() and not enabled())
        replacement = link.with_suffix(".new")
        replacement.symlink_to("/usr")
        replacement.replace(link)
        wait("automatic recovery when free space increases", lambda: not hint() and enabled())
        print("PASS automatic Extract button recovery")

    ui["press"]("KEY_ESC")
    assert form.wait(timeout=8) == 0
    assert list(folder.iterdir()) == [archive]
    print("PASS inline space prediction and destination changes")
    process = subprocess.Popen(["kanso-archives", "--auto-extract", archive],
                               env={**os.environ, "NO_AT_BRIDGE": "0"})
    wait, find, role = ui["wait_for"], ui["find"], ui["Atspi"].Role
    warning = wait("disk space popup", lambda: find(desktop, "Not enough disk space", role.DIALOG)
                   or find(desktop, "Not enough disk space", role.FRAME))
    labels = [label.get_name() for label in ui["find_all"](warning, role.LABEL)]
    assert all(text in labels for text in ("Backup.tar", "Required", "Available", "Space to free")), labels
    assert any("59.6" in text and "GiB" in text for text in labels), labels
    assert find(warning, "OK", role.BUTTON) and not find(warning, "Browse…", role.BUTTON)
    ui["press"]("KEY_ENTER")
    wait("return to extraction", lambda: "Not enough disk space" not in ui["views"]())
    assert "Extract Archives" in ui["views"]()
    assert list(folder.iterdir()) == [archive]
    ui["press"]("KEY_ESC")
    assert process.wait(timeout=8) == 0
    print("PASS low-space popup, sizes, dismissal and unpublished output")


def check_background(ui, window, desktop):
    """Observe the real taskbar client and receive the completion notification."""
    gio, variant = ui["Gio"], ui["V"]
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    bus = gio.bus_get_sync(gio.BusType.SESSION)
    activity, notifications = [], []
    watch = bus.signal_subscribe(
        None, "org.kanso.Taskbar1", "Changed", "/org/kanso/Taskbar", None,
        gio.DBusSignalFlags.NONE, lambda *args: activity.append(args[5].unpack()))
    info = gio.DBusNodeInfo.new_for_xml("""<node><interface name="org.freedesktop.Notifications">
      <method name="GetCapabilities"><arg type="as" direction="out"/></method>
      <method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/>
        <arg type="s" direction="out"/><arg type="s" direction="out"/></method>
      <method name="Notify"><arg type="s"/><arg type="u"/><arg type="s"/><arg type="s"/><arg type="s"/>
        <arg type="as"/><arg type="a{sv}"/><arg type="i"/><arg type="u" direction="out"/></method>
    </interface></node>""")

    def service(_bus, _sender, _path, _iface, method, params, invocation):
        if method == "GetCapabilities":
            invocation.return_value(variant("(as)", (["body"],)))
        elif method == "GetServerInformation":
            invocation.return_value(variant("(ssss)", ("Test", "Test", "1", "1.2")))
        elif method == "Notify":
            notifications.append(params.unpack()[3:5])
            invocation.return_value(variant("(u)", (1,)))

    bus.register_object("/org/freedesktop/Notifications", info.interfaces[0], service)
    bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                  "RequestName", variant("(su)", ("org.freedesktop.Notifications", 0)),
                  None, 0, 2000)
    source = Path.home() / "bulk"
    data = os.urandom(1 << 20)
    with source.open("wb") as file:
        for _ in range(48):
            file.write(data)
    output = source.with_suffix(".zip")
    process = subprocess.Popen(
        ["kanso-archives", "--quick-zip", source.parent, source],
        env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"})

    def click(label):
        button = wait(label, lambda: find(desktop, label, atspi.Role.BUTTON))
        assert atspi.Action.do_action(button, 0)

    click("Pause")
    wait("paused", lambda: find(desktop, "Paused", atspi.Role.LABEL))
    time.sleep(.35)
    assert not output.exists()
    click("Resume")
    ui["focus_thunar"](window)
    wait("background output", output.exists)
    wait("notification", lambda: notifications)
    assert process.wait(3) == 0
    bus.signal_unsubscribe(watch)
    assert any(app == "kanso-archives" and state == "progress" and 0 < x < 1 for app, state, x in activity)
    assert any(app == "kanso-archives" and state == "success" for app, state, _ in activity)
    assert any("finished" in body for title, body in notifications if title == "Kanso Archives")
    with zipfile.ZipFile(output) as content:
        with content.open("bulk") as stream:
            for _ in range(48):
                assert stream.read(len(data)) == data
            assert stream.read(1) == b""
    print("PASS pause, resume, taskbar progress, background notification and ZIP contents")


def check_drag(ui, desktop, window, folder):
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    wf = ui["wayfire"]
    extra = folder / "extra.txt"
    extra.write_bytes(b"another file")
    archive = Path.home() / "sample.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("example.txt", "hello")
        z.writestr("clipboard.txt", "clipboard")

    def place(win, x):
        wf("window-rules/configure-view", id=ui["view_origin"](win)[0],
           geometry=dict(x=x, y=40, width=600, height=550))
        time.sleep(.35)

    ui["focus_thunar"](window)
    place(window, 660)
    ui["launch"]("kanso-archives", str(archive), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    browser = wait("archive", lambda: find(desktop, "sample.zip", atspi.Role.FRAME))
    place(browser, 10)

    def move(x, y):
        wf("stipc/move_cursor", x=x, y=y)
        time.sleep(.16)

    def drag(win, name, target):
        cell = wait(name, lambda: find(win, name, atspi.Role.TABLE_CELL) or find(win, name))
        area = atspi.Component.get_extents(cell, atspi.CoordType.WINDOW)
        _, origin = ui["view_origin"](win)
        x = origin["x"] + area.x + area.width / 2
        y = origin["y"] + area.y + area.height / 2
        move(x, y)
        wf("stipc/feed_button", combo="BTN_LEFT", mode="press")
        time.sleep(.2)
        move(x + 30, y + 10)
        move(*target)
        move(target[0] + 5, target[1] + 5)
        time.sleep(.3)
        wf("stipc/feed_button", combo="BTN_LEFT", mode="release")

    # Right-click an unselected row, then empty space with that row selected.
    cell = wait("archive item", lambda: find(browser, "example.txt", atspi.Role.TABLE_CELL))
    area = atspi.Component.get_extents(cell, atspi.CoordType.WINDOW)
    _, origin = ui["view_origin"](browser)
    search = wait("search toggle", lambda: find(browser, "Search archive", atspi.Role.TOGGLE_BUTTON))
    search_area = atspi.Component.get_extents(search, atspi.CoordType.WINDOW)
    move(origin["x"] + search_area.x - 55, origin["y"] + search_area.y + search_area.height / 2)
    for _ in range(2):
        wf("stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait("path double-click", lambda: search.get_state_set().contains(atspi.StateType.CHECKED))
    time.sleep(.2)
    assert atspi.Component.get_extents(cell, atspi.CoordType.WINDOW).y == area.y
    move(origin["x"] + 230, origin["y"] + 270)
    wf("stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait("dismiss search", lambda: not search.get_state_set().contains(atspi.StateType.CHECKED))
    print("PASS path double-click and click-away search dismissal")
    info = wait("info icon", lambda: find(browser, "Archive information", atspi.Role.BUTTON))
    assert atspi.Action.do_action(info, 0)
    test = wait("integrity action", lambda: find(browser, "Test integrity", atspi.Role.BUTTON))
    assert atspi.Action.do_action(test, 0)
    wait("integrity result", lambda: find(browser, "✓  Integrity test passed.", atspi.Role.LABEL))
    print("PASS archive information and integrity test")
    for y, label in [(area.y + area.height / 2, "Item properties"), (270, "Add items…")]:
        move(origin["x"] + area.x + area.width / 2, origin["y"] + y)
        wf("stipc/feed_button", combo="BTN_RIGHT", mode="full")
        wait(label, lambda: find(desktop, label, atspi.Role.MENU_ITEM))
        ui["press"]("KEY_ESC")
        time.sleep(.2)
    print("PASS archive item and background context menus")

    drag(browser, "example.txt", ui["empty_view_point"](window))
    wait("drag out", (folder / "example.txt").is_file)
    assert (folder / "example.txt").read_bytes() == b"hello"
    original = archive.read_bytes()
    for confirm in (False, True):
        ui["focus_thunar"](window)
        drag(window, "extra.txt", (230, 410))
        add = wait("confirm drop", lambda: find(desktop, "Add to Archive", atspi.Role.BUTTON))
        assert archive.read_bytes() == original
        if not confirm:
            ui["press"]("KEY_ENTER")
            wait("cancel by default", lambda: not find(desktop, "Add to Archive", atspi.Role.BUTTON))
            assert archive.read_bytes() == original
        else:
            assert atspi.Action.do_action(add, 0)
    wait("saved in place", lambda: find(browser, "✓  Changes saved.", atspi.Role.LABEL))
    assert not (Path.home() / "sample 2.zip").exists()
    with zipfile.ZipFile(archive) as z:
        assert z.read("extra.txt") == b"another file"
    assert any(f.read_bytes() == original for f in (Path(os.environ["XDG_DATA_HOME"]) / "Trash/files").glob("sample*.zip"))
    print("PASS drag out, cancel drop, confirmed in-place update and Trash recovery")
    place(browser, 10)

    def select(win, name):
        ui["focus_thunar"](win)
        cell = wait(name, lambda: find(win, name, atspi.Role.TABLE_CELL) or find(win, name))
        area = atspi.Component.get_extents(cell, atspi.CoordType.WINDOW)
        _, origin = ui["view_origin"](win)
        move(origin["x"] + area.x + area.width / 2, origin["y"] + area.y + area.height / 2)
        wf("stipc/feed_button", combo="BTN_LEFT", mode="full")
        time.sleep(.2)

    select(browser, "clipboard.txt")
    ui["press"]("KEY_ENTER")
    viewed = Path.home() / "viewed"
    wait("temporary viewer copy", viewed.exists)
    assert viewed.read_bytes() == b"clipboard"
    select(browser, "clipboard.txt")
    ui["press"]("KEY_LEFTCTRL", "KEY_C")
    wait("clipboard ready", lambda: find(browser, "Copied • Keep this window open until the transfer finishes."))
    ui["focus_thunar"](window)
    ui["press"]("KEY_LEFTCTRL", "KEY_V")
    copied = folder / "clipboard.txt"
    wait("clipboard to Thunar", copied.exists)
    assert copied.read_bytes() == b"clipboard"
    incoming = folder / "incoming.txt"
    incoming.write_bytes(b"pasted")
    select(window, incoming.name)
    ui["press"]("KEY_LEFTCTRL", "KEY_C")
    time.sleep(.25)
    select(browser, "example.txt")
    ui["press"]("KEY_LEFTCTRL", "KEY_V")
    wait("confirm paste", lambda: find(desktop, "Save as New", atspi.Role.BUTTON))
    ui["press"]("KEY_ENTER")
    pasted = Path.home() / "sample 2.zip"
    wait("clipboard into archive", pasted.exists)
    with zipfile.ZipFile(pasted) as z:
        assert z.read(incoming.name) == b"pasted"
    print("PASS temporary viewer and native clipboard transfers in both directions")


if __name__ == "__main__":
    sys.exit(main())
