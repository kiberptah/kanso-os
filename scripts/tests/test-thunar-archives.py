#!/usr/bin/env python3
"""Verify the installed archive plugin and MIME handler under private Wayfire."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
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
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    views = ui["views"]
    folder = Path.home() / "Archive fixtures"
    folder.mkdir()
    source = folder / "Sample notes"
    source.mkdir()
    (source / "résumé.txt").write_bytes(b"original")
    archive = folder / "Sample notes.zip"
    _, window = ui["launch_thunar"]("/usr/bin/thunar", desktop, folder)

    def activate(item):
        assert atspi.Action.do_action(item, 0)

    def menu_action(name, label):
        ui["focus_thunar"](window)
        menu = ui["selection_menu"](window, name)
        actions = {entry.get_name().rstrip(".…"): entry for entry in ui["find_all"](menu, atspi.Role.MENU_ITEM)}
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
    menu_action(archive.name, "Extract To")
    wait("destination form", lambda: "Extract Archives" in views())
    ui["press"]("KEY_ESC")
    wait("cancel", lambda: "Extract Archives" not in views())
    assert not (folder / "Sample notes 2").exists()
    menu_action(archive.name, "Extract Here")
    output = folder / "Sample notes 2/résumé.txt"
    wait("numbered folder", output.is_file)
    assert output.read_bytes() == (source / "résumé.txt").read_bytes()
    subprocess.run(["gio", "open", archive], check=True)
    wait("default browser", lambda: "Sample notes.zip — Kanso Archives" in views())
    print("PASS Thunar creation, Save as New, cancellation, extraction and default browser")
    check_drag(ui, desktop, window, folder)


def check_drag(ui, desktop, window, folder):
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    wf = ui["wayfire"]
    extra = folder / "extra.txt"
    extra.write_bytes(b"another file")
    archive = Path.home() / "sample.zip"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("example.txt", "hello")

    def place(win, x):
        wf("window-rules/configure-view", id=ui["view_origin"](win)[0],
           geometry=dict(x=x, y=40, width=600, height=550))
        time.sleep(.35)

    ui["focus_thunar"](window)
    place(window, 660)
    ui["launch"]("kanso-archives", str(archive), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    browser = wait("archive", lambda: find(desktop, "sample.zip — Kanso Archives", atspi.Role.FRAME))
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

    drag(browser, "example.txt", ui["empty_view_point"](window))
    wait("drag out", (folder / "example.txt").is_file)
    assert (folder / "example.txt").read_bytes() == b"hello"
    ui["focus_thunar"](window)
    drag(window, "extra.txt", (230, 410))
    revised = Path.home() / "sample 2.zip"
    wait("revised archive", revised.is_file)
    with zipfile.ZipFile(revised) as z:
        assert z.read("extra.txt") == b"another file"
    print("PASS drag from the archive into Thunar and back into a revised copy")


if __name__ == "__main__":
    sys.exit(main())
