#!/usr/bin/env python3
"""Exercise Kanso GTK clients and the real Thunar picker under private Wayfire."""

import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def main():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        return subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "75", sys.executable, *sys.argv,
        ])

    binaries = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else Path("/usr/bin")
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-chooser.py"))
    wait, find, click = ui["wait_for"], ui["find"], ui["click"]
    views, press, atspi = ui["views"], ui["press"], ui["Atspi"]
    config = Path(os.environ["XDG_CONFIG_HOME"])
    home = Path.home()
    (home / ".config").symlink_to(config)
    for name in ("kanso", "hypr"):
        shutil.copytree(ROOT / "configs/skel/.config" / name, config / name)
    os.environ["XDG_CURRENT_DESKTOP"] = "wayfire"
    ui["start_session"]("thunar", with_settings=True)
    desktop = atspi.get_desktop(0)
    ui["launch"]("awww-daemon")
    client = dict(GTK_USE_PORTAL="1", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")

    def chooser(title):
        window = wait(title, lambda: find(desktop, title))
        wait("Thunar footer", lambda: find(window, "New Folder", atspi.Role.BUTTON))
        wait("Wayland parent", lambda: views().get(title, {}).get("parent", -1) > 0)
        return window

    # Begin on an existing image so both requests must preserve the folder.
    folder = home / "Pictures/Wallpapers"
    folder.mkdir(parents=True)
    image = folder / "Photo.png"
    shutil.copyfile(ROOT / "configs/wallpapers/kanso-dark.png", image)
    original = image.read_bytes()
    ui["launch"](binaries / "kanso-paint", image, **client)
    wait("Paint", lambda: "Photo.png — Kanso Paint" in views())
    press("KEY_LEFTCTRL", "KEY_O")
    window = chooser("Open project or image")
    wait("Paint folder", lambda: find(window, image.name))
    click(window, "Cancel")
    wait("cancel open", lambda: "Open project or image" not in views())
    press("KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_S")
    window = chooser("Save image · .png or .kpaint")
    wait("suggested name", lambda: find(window, image.name, atspi.Role.TEXT))
    click(window, "Save")
    click(desktop, "Save as New")
    wait("numbered copy", lambda: "Photo 2.png — Kanso Paint" in views())
    assert image.read_bytes() == original and (folder / "Photo 2.png").is_file()
    print("PASS Paint open, cancel and Save as New", flush=True)

    ui["launch"](binaries / "kanso-launcher-daemon", **client)
    wait("launcher ready", (runtime / "kanso-launcher.sock").is_socket)
    program = home / "My program"
    program.mkdir()
    shutil.copy("/usr/bin/true", program / "app")
    shutil.copyfile(image, program / "App icon.png")
    subprocess.run([binaries / "kanso-launcher", "--add-executable", program / "app"], check=True)
    editor = wait("editor", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))

    def icon_field(node):
        if node.get_role() == atspi.Role.TEXT and node.get_name() == "Icon":
            return node
        for i in range(node.get_child_count()):
            if result := icon_field(node.get_child_at_index(i)):
                return result
        return None

    entry = wait("icon field", lambda: icon_field(editor))
    click(editor, "Choose an icon image")
    window = chooser("Choose an icon")
    wait("binary folder", lambda: find(window, "App icon.png", atspi.Role.TABLE_CELL))
    click(window, "Cancel")
    wait("cancel icon", lambda: "Choose an icon" not in views())
    assert atspi.Text.get_text(entry, 0, -1) == ""
    print("PASS Launcher opens the binary folder without an icon", flush=True)
    assert atspi.EditableText.set_text_contents(entry, str(image))
    click(editor, "Choose an icon image")
    window = chooser("Choose an icon")
    target = wait("current icon", lambda: find(window, image.name, atspi.Role.TABLE_CELL))
    wait("preselection", lambda: target.get_state_set().contains(atspi.StateType.SELECTED))
    other = find(window, "Photo 2.png", atspi.Role.TABLE_CELL)
    ui["left_click"](window, other)
    click(window, "Choose")
    wait("changed icon", lambda: atspi.Text.get_text(entry, 0, -1) == str(folder / "Photo 2.png"))
    click(editor, "Cancel")
    print("PASS Launcher preselection and icon change", flush=True)

    library = config / "kanso/wallpapers.json"
    ui["launch"](binaries / "kanso-settings", "daemon", "--show-on-start", "--page", "appearance#wallpaper", **client)
    click(desktop, "Add image")
    window = chooser("Choose Wallpaper")
    for i, name in enumerate(("Photo.png", "Photo 2.png")):
        cell = wait(name, lambda: find(window, name, atspi.Role.TABLE_CELL))
        _, row, _ = atspi.TableCell.get_position(cell)
        while cell.get_role() == atspi.Role.TABLE_CELL:
            cell = cell.get_parent()
        if i == 0:
            atspi.Selection.clear_selection(cell)
        assert atspi.Table.add_row_selection(cell, row)
    click(window, "Apply")
    expected = {str(image), str(folder / "Photo 2.png")}
    wait("wallpaper selection", lambda: library.exists()
         and expected.issubset(json.loads(library.read_text())["custom"]))
    print("PASS Wallpaper multi-selection and Apply", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
