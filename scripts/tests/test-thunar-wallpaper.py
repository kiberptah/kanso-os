#!/usr/bin/env python3
"""Exercise the installed Thunar wallpaper plugin and Settings on private Wayfire."""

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
            "timeout", "45", sys.executable, __file__,
        ])

    # Reuse the chooser suite's Wayfire, AT-SPI and pointer helpers.
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-chooser.py"))
    wait_for, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    os.environ["XDG_CURRENT_DESKTOP"] = "wayfire"
    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    for folder in ("kanso", "hypr"):
        shutil.copytree(ROOT / "configs/skel/.config" / folder, config / folder)
    library = config / "kanso/wallpapers.json"
    lock = config / "hypr/hyprlock.conf"
    folder = Path.home() / "Photos"
    folder.mkdir()
    image = folder / "L'été (日) $1.PNG"
    source = ROOT / "configs/wallpapers/kanso-dark.png"
    shutil.copyfile(source, image)

    ui["start_session"]("thunar")
    desktop = atspi.get_desktop(0)
    ui["launch"]("awww-daemon")
    ui["launch"]("thunar", folder, NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    window = wait_for("Photos", lambda: find(desktop, "Photos - Thunar", atspi.Role.FRAME))
    row = wait_for("photo", lambda: find(window, image.name, atspi.Role.TABLE_CELL))

    def settings_visible():
        result = subprocess.run(["kanso-settings", "status", "--json"], capture_output=True, text=True)
        if result.returncode == 0:
            status = json.loads(result.stdout)
            return status.get("visible") and status.get("active_page") == "appearance"
        return False

    def applied():
        result = subprocess.run(["awww", "query"], capture_output=True, text=True)
        return str(image) in result.stdout and library.exists() and str(image) in lock.read_text()

    for attempt in range(2):
        if attempt:
            subprocess.run(["kanso-settings", "hide"], check=True)
            wait_for("Settings hidden", lambda: not settings_visible())
        menu = ui["right_click"](window, row)
        ui["click"](menu, "Set as wallpaper", atspi.Role.MENU_ITEM)
        wait_for("Appearance", settings_visible)
        wait_for("wallpaper applied", applied)
        assert json.loads(library.read_text())["custom"] == [str(image)]
        assert image.read_bytes() == source.read_bytes()
    print("PASS: Thunar opened Appearance, applied the original image and saved it once.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
