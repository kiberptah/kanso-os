#!/usr/bin/env python3
"""Exercise Thunar's upgraded Select by Pattern modal card under private Wayfire."""

from gi.repository import GLib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]


def find_showing(root, atspi, name, role=None, substr=False):
    if root is None:
        return None
    try:
        node_name = root.get_name() or ""
        matched = (name in node_name) if substr else (node_name == name)
        if (role is None or root.get_role() == role) and matched:
            if root.get_state_set().contains(atspi.StateType.SHOWING):
                return root
        count = root.get_child_count()
    except GLib.Error:
        return None
    for idx in range(count):
        try:
            child = root.get_child_at_index(idx)
        except GLib.Error:
            continue
        match = find_showing(child, atspi, name, role, substr=substr)
        if match is not None:
            return match
    return None


def main():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        return subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "60", sys.executable, *sys.argv,
        ])

    thunar = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "thunar"
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-chooser.py"))
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    left_click, press = ui["left_click"], ui["press"]

    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    data_home = Path.home() / ".local/share"
    os.environ["XDG_DATA_HOME"] = str(data_home)
    skel = ROOT / "configs/skel"
    shutil.copytree(skel / ".config/kanso", config / "kanso")
    shutil.copytree(skel / ".local/share/themes", data_home / "themes")

    ui["start_session"](thunar)

    folder = Path.home() / "PatternTest"
    folder.mkdir()
    (folder / "Archive").mkdir()
    (folder / "Photos").mkdir()
    for name in (
        "IMG_0421.png",
        "IMG_0422.png",
        "vacation.jpg",
        "clip.mp4",
        "report_q1.pdf",
        "report_q2.pdf",
        "notes-draft.txt",
        "readme.md",
    ):
        (folder / name).write_text("demo\n", encoding="utf-8")

    process = subprocess.Popen(
        [thunar, str(folder)],
        cwd=Path.home(),
        env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"},
    )
    try:
        desktop = atspi.get_desktop(0)
        title = "PatternTest - Thunar"
        win = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))
        time.sleep(0.3)

        # 1. Open Select by Pattern (Ctrl+S), verify Quick Pick chips and disabled initial Select.
        press("KEY_LEFTCTRL", "KEY_S")
        dlg = wait("Select by Pattern dialog", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG))
        select_btn = wait("Initial Select button", lambda: find_showing(dlg, atspi, "Select", atspi.Role.PUSH_BUTTON))
        assert not select_btn.get_state_set().contains(atspi.StateType.SENSITIVE), "Select should start disabled"

        for chip_name in ("Folders", "Images", "Videos", "Documents", "Text"):
            assert wait(
                f"{chip_name} quick pick chip",
                lambda n=chip_name: find_showing(dlg, atspi, n, atspi.Role.PUSH_BUTTON),
            ) is not None
        assert find_showing(dlg, atspi, "Audio", atspi.Role.PUSH_BUTTON) is None, "Absent categories should stay hidden"

        # 2. Click Images chip -> fills *.png, *.jpg -> 3 items match -> Select 3 enabled.
        img_chip = find_showing(dlg, atspi, "Images", atspi.Role.PUSH_BUTTON)
        left_click(dlg, img_chip)
        wait("3 items match status", lambda: find_showing(dlg, atspi, "3 items match", atspi.Role.LABEL) is not None)
        sel3 = wait("Select 3 button", lambda: find_showing(dlg, atspi, "Select 3", atspi.Role.PUSH_BUTTON))
        assert sel3.get_state_set().contains(atspi.StateType.SENSITIVE)

        # 3. Combine with Videos chip -> 4 items match -> Select 4.
        vid_chip = find_showing(dlg, atspi, "Videos", atspi.Role.PUSH_BUTTON)
        left_click(dlg, vid_chip)
        wait("4 items match status", lambda: find_showing(dlg, atspi, "4 items match", atspi.Role.LABEL) is not None)

        # 4. Click Folders chip -> selects 2 folders.
        folders_chip = find_showing(dlg, atspi, "Folders", atspi.Role.PUSH_BUTTON)
        left_click(dlg, folders_chip)
        wait("2 items match (Folders)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)

        # 5. Click report_*.pdf example -> 2 items match -> expand Options -> toggle regex & check invalid regex handling.
        ex_btn = wait("report_*.pdf example", lambda: find_showing(dlg, atspi, "report_*.pdf", atspi.Role.PUSH_BUTTON))
        left_click(dlg, ex_btn)
        wait("2 items match (report_*.pdf)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)

        opts_btn = wait("Options disclosure", lambda: find_showing(dlg, atspi, "▸ Options", atspi.Role.PUSH_BUTTON))
        left_click(dlg, opts_btn)
        regex_chk = wait("Use regular expression", lambda: find_showing(dlg, atspi, "Use regular expression", atspi.Role.CHECK_BOX))
        left_click(dlg, regex_chk)
        entry = wait("Pattern entry", lambda: find_showing(dlg, atspi, "Pattern", atspi.Role.TEXT))
        entry.set_text_contents("[invalid")
        wait("Invalid regex error", lambda: find_showing(dlg, atspi, "Invalid regular expression", atspi.Role.LABEL) is not None)
        sel_disabled = wait("Disabled Select on invalid regex", lambda: find_showing(dlg, atspi, "Select", atspi.Role.PUSH_BUTTON))
        assert not sel_disabled.get_state_set().contains(atspi.StateType.SENSITIVE)

        # Valid regex matches IMG_0421.png and IMG_0422.png -> click Select 2 and verify selection in statusbar.
        entry.set_text_contents(r"^IMG_\d{4}\.png$")
        wait("2 items match (regex)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)
        sel2 = wait("Select 2 button", lambda: find_showing(dlg, atspi, "Select 2", atspi.Role.PUSH_BUTTON))
        left_click(dlg, sel2)
        wait("Dialog closed", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG) is None)
        wait(
            "IMG_0421.png selected",
            lambda: (cell := find_showing(win, atspi, "IMG_0421.png")) is not None
            and cell.get_state_set().contains(atspi.StateType.SELECTED),
        )
        wait(
            "IMG_0422.png selected",
            lambda: (cell := find_showing(win, atspi, "IMG_0422.png")) is not None
            and cell.get_state_set().contains(atspi.StateType.SELECTED),
        )
        vac = find_showing(win, atspi, "vacation.jpg")
        assert vac is not None and not vac.get_state_set().contains(atspi.StateType.SELECTED), (
            "vacation.jpg should not be selected by ^IMG_\\d{4}\\.png$"
        )

        # 6. Reopen with active selection -> Add to current selection checkbox is available; Escape cancels cleanly.
        press("KEY_LEFTCTRL", "KEY_S")
        dlg = wait("Dialog reopened", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG))
        opts_btn = wait("Options disclosure again", lambda: find_showing(dlg, atspi, "▸ Options", atspi.Role.PUSH_BUTTON))
        left_click(dlg, opts_btn)
        wait(
            "Add to current selection shown",
            lambda: find_showing(dlg, atspi, "Add to current selection", atspi.Role.CHECK_BOX) is not None,
        )
        press("KEY_ESC")
        wait("Dialog closed on Escape", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG) is None)

        print("PASS: Thunar upgraded Select by Pattern modal verified under private Wayfire.")
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
