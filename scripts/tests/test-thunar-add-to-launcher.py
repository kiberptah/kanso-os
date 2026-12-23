#!/usr/bin/env python3
"""Check executable shortcuts from Thunar through Start and the launcher in private Wayfire."""

import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time

from test_sfwbar_launcher_drop import START_BAR

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("thunar", nargs="?", type=Path, default=Path("/usr/bin/thunar"))
    parser.add_argument("--launcher-dir", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--sfwbar", type=Path, default=Path("/usr/bin/sfwbar"))
    parser.add_argument("--appimage", type=Path, default=Path("/usr/bin/kanso-appimage"))
    args = parser.parse_args()
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        # The daemon can lose its bus name after the last assertion, when
        # dbus-run-session exits. Include shutdown in the regression check.
        result = subprocess.run([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "45", sys.executable, *sys.argv,
        ], stderr=subprocess.PIPE)
        sys.stderr.buffer.write(result.stderr)
        if b"panicked at" in result.stderr:
            raise RuntimeError("Launcher panicked during the isolated session")
        return result.returncode

    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-clipboard-image-paste.py"))
    desktop = ui["start_session"]()
    find, wait_for, atspi = ui["find"], ui["wait_for"], ui["Atspi"]
    launcher = args.launcher_dir.resolve()
    # The private session has no user systemd manager. Preserve argument
    # boundaries when the test explicitly launches its own harmless fixture.
    (runtime / "kanso-appimage").symlink_to(args.appimage.resolve())
    scope = runtime / "systemd-run"
    scope.write_text('#!/bin/sh\nset -eu\nwhile [ "$1" != -- ]; do shift; done\nshift\nexec "$@"\n')
    scope.chmod(0o700)
    os.environ["PATH"] = f"{runtime}:{launcher}:{os.environ['PATH']}"
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/launcher.json"
    bar = runtime / "bar.config"
    bar.write_text(START_BAR)
    ui["launch"](args.sfwbar.resolve(), "-f", bar, GIO_USE_VFS="local",
                 LD_LIBRARY_PATH=str(args.sfwbar.resolve().parent.parent / "lib/sfwbar"))
    daemon = ui["launch"](launcher / "kanso-launcher-daemon", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    wait_for("launcher", (runtime / "kanso-launcher.sock").is_socket)
    folder = Path.home() / "Programs"
    folder.mkdir()
    (folder / "Folder").mkdir()
    shutil.copy("/usr/bin/true", folder / "Binary")
    executable = folder / "L'été $1 (日)"
    executable.write_text("#!/usr/bin/env python3\nfrom pathlib import Path\n"
                          "(Path.home() / 'ran').write_text(__file__)\n")
    executable.chmod(0o755)
    (folder / "Not executable").write_bytes(executable.read_bytes())
    shortcut = folder / "Existing.desktop"
    shortcut.write_text("[Desktop Entry]\nType=Application\nName=Existing\nExec=steam steam://rungameid/431730\nIcon=steam\n")
    shortcut.chmod(0o644)
    shutil.copy(shortcut, folder / "Other.DESKTOP")

    bundle = folder / "Paint.AppImage"
    appdir = runtime / "appdir"
    appdir.mkdir()
    (appdir / "paint.desktop").write_text("[Desktop Entry]\nName=Test Paint\nType=Application\nExec=paint\n")
    payload = runtime / "payload"
    subprocess.run(["mksquashfs", appdir, payload, "-quiet", "-noappend"], check=True)
    header = bytearray(64)
    header[:11] = b"\x7fELF\x02\x01\x01\x00AI\x02"
    header[40] = header[58] = 64
    bundle.write_bytes(header + payload.read_bytes())
    _, window = ui["launch_thunar"](str(args.thunar.resolve()), desktop, folder)

    def review():
        wait_for("review window", lambda: ui["views"]().get("Add to Launcher"))
        prompt = wait_for("accessible review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
        assert find(prompt, str(executable), atspi.Role.LABEL)
        assert not config.exists() and not (Path.home() / "ran").exists()
        return prompt

    def cancel(parent=window):
        ui["press"]("KEY_ESC")
        wait_for("cancel", lambda: "Add to Launcher" not in ui["views"]())
        assert not config.exists()
        ui["focus_thunar"](parent)

    def action(filename):
        menu = ui["selection_menu"](window, filename)
        send_to = wait_for("Send To", lambda: find(menu, "Send To"))
        return find(send_to, "Add to Launcher…", atspi.Role.MENU_ITEM)

    for name in ("Folder", "Not executable", shortcut.name, "Other.DESKTOP"):
        assert action(name) is None, name
        ui["close_popup"](window)
    assert action("Binary") is not None
    ui["close_popup"](window)
    ui["press"]("KEY_LEFTCTRL", "KEY_A")
    assert action(executable.name) is None, "multiple selection"
    ui["close_popup"](window)
    ui["press"]("KEY_HOME")
    item = action(executable.name)
    assert item is not None
    assert atspi.Action.do_action(item, 0)
    review()
    cancel()
    print("PASS Send To only offers eligible files and Cancel leaves no shortcut")

    def properties(name):
        menu = ui["selection_menu"](window, name)
        assert atspi.Action.do_action(find(menu, "Properties...", atspi.Role.MENU_ITEM), 0)
        return wait_for("Properties", lambda: ui["find_error_dialog"](desktop))

    def add_button(dialog):
        button = find(dialog, "Add to Launcher…", atspi.Role.PUSH_BUTTON)
        if button and button.get_state_set().contains(atspi.StateType.SHOWING):
            return button
        return None

    for name in ("Folder", "Not executable", shortcut.name, "Other.DESKTOP", bundle.name):
        dialog = properties(name)
        if name in ("Folder", "Not executable"):
            assert add_button(dialog) is None, name
        else:
            wait_for("import from Properties", lambda: add_button(dialog))
        ui["dismiss_dialog"](desktop, dialog)
    dialog = properties(executable.name)
    wait_for("Properties shortcut", lambda: add_button(dialog))
    executable.chmod(0o644)
    wait_for("permission revoked", lambda: not add_button(dialog))
    executable.chmod(0o755)
    button = wait_for("permission restored", lambda: add_button(dialog))
    assert atspi.Action.do_action(button, 0)
    review()
    cancel(dialog)
    ui["dismiss_dialog"](desktop, dialog)
    ui["focus_thunar"](window)
    print("PASS Properties follows execute permission and opens the same review")

    def geometry(app_id):
        return next((v["geometry"] for v in ui["wayfire"]("window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app_id), None)

    def move(x, y):
        ui["wayfire"]("stipc/move_cursor", x=x, y=y)
        time.sleep(.1)

    def drag(into_launcher, source=executable):
        cell = find(window, source.name, atspi.Role.TABLE_CELL) or find(window, source.name)
        _, origin = ui["view_origin"](window)
        area = atspi.Component.get_extents(cell, atspi.CoordType.WINDOW)
        x = origin["x"] + area.x + area.width / 2
        y = origin["y"] + area.y + area.height / 2
        move(x, y)
        ui["wayfire"]("stipc/feed_button", combo="BTN_LEFT", mode="press")
        time.sleep(.1)
        move(x + 40, y + 15)
        taskbar = wait_for("taskbar", lambda: geometry("sfwbar"))
        move(taskbar["x"] + 25, taskbar["y"] + taskbar["height"] / 2)
        if into_launcher:
            panel = wait_for("open on hover", lambda: geometry("kanso-launcher"))
            time.sleep(.35)
            move(panel["x"] + 150, panel["y"] + 165)
        ui["wayfire"]("stipc/feed_button", combo="BTN_LEFT", mode="release")
        if source == executable:
            return review()
        return None

    from gi.repository import GLib
    applications = Path(GLib.get_user_data_dir()) / "applications"
    menu = ui["selection_menu"](window, shortcut.name)
    direct = find(menu, "Add to Launcher…", atspi.Role.MENU_ITEM)
    assert direct and atspi.Action.do_action(direct, 0)
    prompt = wait_for("desktop review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
    assert find(prompt, "steam steam://rungameid/431730", atspi.Role.LABEL)
    cancel()
    assert not list(applications.glob("kanso-import-*.desktop"))
    drag(False, shortcut)
    prompt = wait_for("drop review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
    assert atspi.Action.do_action(find(prompt, "Add", atspi.Role.PUSH_BUTTON), 0)
    imported = wait_for("desktop import", lambda: next(applications.glob("kanso-import-*.desktop"), None))
    assert "Exec=steam steam://rungameid/431730" in imported.read_text()
    assert shortcut.exists()
    ui["focus_thunar"](window)
    drag(True, bundle)
    prompt = wait_for("AppImage review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
    dismiss = find(prompt, "Cancel", atspi.Role.PUSH_BUTTON)
    wait_for("safe focus", lambda: dismiss.get_state_set().contains(atspi.StateType.FOCUSED))
    ui["press"]("KEY_ESC")
    wait_for("cancelled AppImage", lambda: "Add to Launcher" not in ui["views"]())
    assert not list(applications.glob("kanso-appimage-*.desktop"))
    assert not (Path.home() / "Applications" / bundle.name).exists()
    ui["focus_thunar"](window)
    menu = ui["selection_menu"](window, bundle.name)
    assert atspi.Action.do_action(find(menu, "Add to Launcher…", atspi.Role.MENU_ITEM), 0)
    prompt = wait_for("AppImage menu review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
    entry = find(prompt, "Name", atspi.Role.TEXT)
    add = find(prompt, "Add", atspi.Role.PUSH_BUTTON)
    assert atspi.Text.get_text(entry, 0, -1) == "Test Paint"
    assert atspi.EditableText.set_text_contents(entry, " ")
    wait_for("blank disabled", lambda: not add.get_state_set().contains(atspi.StateType.SENSITIVE))
    assert atspi.Action.do_action(find(prompt, "Reset", atspi.Role.PUSH_BUTTON), 0)
    wait_for("name reset", lambda: atspi.Text.get_text(entry, 0, -1) == "Test Paint")
    assert atspi.EditableText.set_text_contents(entry, "My Paint")
    assert atspi.Action.do_action(add, 0)
    registered = wait_for("AppImage registration", lambda: next(applications.glob("kanso-appimage-*.desktop"), None))
    assert "Name=My Paint" in registered.read_text()
    assert (Path.home() / "Applications" / bundle.name).read_bytes() == bundle.read_bytes()
    assert "Add to Launcher" not in ui["views"]()
    print("PASS desktop context menu, reviewed Start drop and AppImage cancellation, reset and rename")
    ui["focus_thunar"](window)
    drag(False)
    cancel()
    prompt = drag(True)
    advanced = find(prompt, "Advanced")
    while advanced and not advanced.get_state_set().contains(atspi.StateType.EXPANDABLE):
        advanced = advanced.get_parent()
    assert advanced and atspi.Action.do_action(advanced, 0)
    create = wait_for("create desktop file", lambda: find(prompt, "Create desktop file", atspi.Role.CHECK_BOX))
    assert create.get_state_set().contains(atspi.StateType.CHECKED)
    assert atspi.Action.do_action(create, 0)
    wait_for("opt out", lambda: not create.get_state_set().contains(atspi.StateType.CHECKED))
    assert atspi.Action.do_action(create, 0)
    wait_for("opt in", lambda: create.get_state_set().contains(atspi.StateType.CHECKED))
    assert atspi.Action.do_action(find(prompt, "Add", atspi.Role.PUSH_BUTTON), 0)
    wait_for("saved shortcut", config.exists)
    shortcuts = json.loads(config.read_text())["shortcuts"]
    assert [item["path"] for item in shortcuts.values()] == [str(executable)]
    assert executable.exists() and not (Path.home() / "ran").exists()
    print("PASS direct and hover drops require confirmation and preserve the exact executable")
    shortcut_id = next(iter(shortcuts))

    def saved_path():
        saved = json.loads(config.read_text())["shortcuts"]
        assert list(saved) == [shortcut_id]
        return Path(saved[shortcut_id]["path"])

    def activate(path):
        subprocess.run([launcher / "kanso-launcher", "launch", "--", shortcut_id],
                       check=True, timeout=5)
        ran = Path.home() / "ran"
        wait_for("explicit launch", lambda: ran.exists() and ran.read_text() == str(path))

    activate(executable)
    print("PASS only explicit activation runs the saved program")
    elsewhere = Path.home() / "Elsewhere"
    elsewhere.mkdir()
    moved = executable.rename(elsewhere / "New 'name' $HOME %U")
    shutil.copy("/usr/bin/false", executable)
    wait_for("move and rename", lambda: saved_path() == moved)
    activate(moved)
    folder = elsewhere.rename(Path.home() / "Moved folder")
    moved = folder / moved.name
    wait_for("parent rename", lambda: saved_path() == moved)
    moved = moved.rename(folder / "Immediate")
    activate(moved)
    wait_for("rapid launch after rename", lambda: saved_path() == moved)
    print("PASS same shortcut tracks moves, replaced names and parent renames")

    from gi.repository import Gio
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    def transfer(method, src, dst):
        bus.call_sync("org.xfce.Thunar", "/org/xfce/FileManager", "org.xfce.FileManager",
                      method, GLib.Variant("(sassss)", (str(src.parent), [src.as_uri()], dst.as_uri(), "", "")),
                      None, Gio.DBusCallFlags.NONE, 5000, None)
        wait_for(method, (dst / src.name).is_file)

    # Kanso mounts /tmp as tmpfs and /var/tmp on the root filesystem.
    with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp:
        dest = Path(tmp)
        copy_dir = dest / "Copy"
        copy_dir.mkdir()
        transfer("CopyInto", moved, copy_dir)
        assert saved_path() == moved
        transfer("MoveInto", moved, dest)
        wait_for("move to another volume", lambda: saved_path() == dest / moved.name)
        assert not moved.exists()
        transfer("MoveInto", dest / moved.name, moved.parent)
        wait_for("move back", lambda: saved_path() == moved)
        print("PASS Thunar copies leave the shortcut alone and moves update it",
              "across filesystems" if dest.stat().st_dev != moved.stat().st_dev else "on one filesystem")

    ui["stop_proc"](daemon)
    ui["launch"](launcher / "kanso-launcher-daemon", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    wait_for("restarted launcher", lambda: json.loads(subprocess.check_output(
        [launcher / "kanso-launcher", "status", "--json"], timeout=3
    ))["running"])
    (Path.home() / "ran").unlink()
    activate(moved)
    print("PASS the new location survives launcher restart")
    exported = Path(GLib.get_user_data_dir()) / "applications" / (
        "kanso-shortcut-" + shortcut_id.removeprefix("executable:") + ".desktop")
    info = Gio.DesktopAppInfo.new_from_filename(str(exported))
    ran = Path.home() / "ran"
    ran.unlink()
    assert info.launch([], None)
    wait_for("desktop file launch", lambda: ran.exists() and ran.read_text() == str(moved))
    print("PASS other apps can use the desktop file after moves and restart")

    ui["focus_thunar"](window)
    dialog = properties("Binary")
    assert atspi.Action.do_action(wait_for("binary action", lambda: add_button(dialog)), 0)
    prompt = wait_for("review binary", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
    binary = Path.home() / "Programs/Binary"
    assert find(prompt, str(binary), atspi.Role.LABEL)
    assert atspi.Action.do_action(find(prompt, "Add", atspi.Role.PUSH_BUTTON), 0)
    wait_for("binary shortcut", lambda: len(json.loads(config.read_text())["shortcuts"]) == 2)
    assert {Path(s["path"]) for s in json.loads(config.read_text())["shortcuts"].values()} == {binary, moved}
    binary_id, = json.loads(config.read_text())["shortcuts"].keys() - {shortcut_id}
    assert (exported.parent / f"kanso-shortcut-{binary_id.removeprefix('executable:')}.desktop").is_file()
    assert binary.read_bytes() == Path("/usr/bin/true").read_bytes()
    print("PASS Properties adds a native binary alongside the moved shortcut")
    return 0


if __name__ == "__main__":
    sys.exit(main())
