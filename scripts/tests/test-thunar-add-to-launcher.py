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
import time

from test_sfwbar_launcher_drop import START_BAR

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("thunar", nargs="?", type=Path, default=Path("/usr/bin/thunar"))
    parser.add_argument("--launcher-dir", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--sfwbar", type=Path, default=Path("/usr/bin/sfwbar"))
    args = parser.parse_args()
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        return subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "45", sys.executable, *sys.argv,
        ])

    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-clipboard-image-paste.py"))
    desktop = ui["start_session"]()
    find, wait_for, atspi = ui["find"], ui["wait_for"], ui["Atspi"]
    launcher = args.launcher_dir.resolve()
    # The private session has no user systemd manager. Preserve argument
    # boundaries when the test explicitly launches its own harmless fixture.
    scope = runtime / "systemd-run"
    scope.write_text('#!/bin/sh\nset -eu\nwhile [ "$1" != -- ]; do shift; done\nshift\nexec "$@"\n')
    scope.chmod(0o700)
    os.environ["PATH"] = f"{runtime}:{launcher}:{os.environ['PATH']}"
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/launcher.json"
    bar = runtime / "bar.config"
    bar.write_text(START_BAR)
    ui["launch"](args.sfwbar.resolve(), "-f", bar, GIO_USE_VFS="local",
                 LD_LIBRARY_PATH=str(args.sfwbar.resolve().parent.parent / "lib/sfwbar"))
    ui["launch"](launcher / "kanso-launcher-daemon", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    wait_for("launcher", (runtime / "kanso-launcher.sock").is_socket)
    folder = Path.home() / "Programs"
    folder.mkdir()
    (folder / "Folder").mkdir()
    shutil.copy("/usr/bin/true", folder / "Binary")
    executable = folder / "L'été $1 (日)"
    executable.write_text("#!/usr/bin/env python3\nfrom pathlib import Path\n(Path.home() / 'ran').touch()\n")
    executable.chmod(0o755)
    (folder / "Not executable").write_bytes(executable.read_bytes())
    shortcut = folder / "Existing.desktop"
    shortcut.write_text("[Desktop Entry]\nType=Application\nName=Existing\nExec=true\n")
    shortcut.chmod(0o755)
    shutil.copy(shortcut, folder / "Other.DESKTOP")

    _, window = ui["launch_thunar"](str(args.thunar.resolve()), desktop, folder)

    def review():
        wait_for("review window", lambda: ui["views"]().get("Add to Launcher"))
        prompt = wait_for("accessible review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
        assert find(prompt, str(executable), atspi.Role.LABEL)
        assert not config.exists() and not (Path.home() / "ran").exists()
        return prompt

    def cancel():
        ui["press"]("KEY_ESC")
        wait_for("cancel", lambda: "Add to Launcher" not in ui["views"]())
        assert not config.exists()
        ui["focus_thunar"](window)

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

    def geometry(app_id):
        return next((v["geometry"] for v in ui["wayfire"]("window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app_id), None)

    def move(x, y):
        ui["wayfire"]("stipc/move_cursor", x=x, y=y)
        time.sleep(.1)

    def drag(into_launcher):
        cell = find(window, executable.name, atspi.Role.TABLE_CELL) or find(window, executable.name)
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
        return review()

    drag(False)
    cancel()
    prompt = drag(True)
    assert atspi.Action.do_action(find(prompt, "Add", atspi.Role.PUSH_BUTTON), 0)
    wait_for("saved shortcut", config.exists)
    shortcuts = json.loads(config.read_text())["shortcuts"]
    assert [item["path"] for item in shortcuts.values()] == [str(executable)]
    assert executable.exists() and not (Path.home() / "ran").exists()
    print("PASS direct and hover drops require confirmation and preserve the exact executable")
    subprocess.run([launcher / "kanso-launcher", "launch", "--", next(iter(shortcuts))],
                   check=True, timeout=5)
    wait_for("explicit launch", (Path.home() / "ran").exists)
    print("PASS only explicit activation runs the saved program")
    return 0


if __name__ == "__main__":
    sys.exit(main())
