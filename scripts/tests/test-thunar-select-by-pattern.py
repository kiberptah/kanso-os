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

        # 1. Open Select by Pattern (Ctrl+S), verify all 7 static Quick Pick chips and fixed geometry.
        press("KEY_LEFTCTRL", "KEY_S")
        dlg = wait("Select by Pattern dialog", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG))
        select_btn = wait("Initial Select button", lambda: find_showing(dlg, atspi, "Select", atspi.Role.PUSH_BUTTON))
        assert not select_btn.get_state_set().contains(atspi.StateType.SENSITIVE), "Select should start disabled"

        time.sleep(0.15)
        base_ext = dlg.get_extents(atspi.CoordType.SCREEN)
        base_size = (base_ext.width, base_ext.height)
        assert base_size[0] >= 460 and base_size[1] >= 300, f"Unexpected dialog size {base_size}"

        def assert_same_size(stage: str) -> None:
            time.sleep(0.08)
            ext = dlg.get_extents(atspi.CoordType.SCREEN)
            got = (ext.width, ext.height)
            assert got == base_size, f"Dialog resized at '{stage}': {base_size} -> {got}"

        for chip_name in ("Folders", "Images", "Videos", "Audio", "Documents", "Text", "Archives"):
            assert wait(
                f"{chip_name} quick pick chip",
                lambda n=chip_name: find_showing(dlg, atspi, n, atspi.Role.PUSH_BUTTON),
            ) is not None

        add_chk_initial = wait(
            "Add to current selection initially disabled",
            lambda: find_showing(dlg, atspi, "Add to current selection", atspi.Role.CHECK_BOX),
        )
        assert not add_chk_initial.get_state_set().contains(atspi.StateType.SENSITIVE), (
            "Add to current selection should be disabled when nothing is selected"
        )

        entry = wait("Pattern entry", lambda: find_showing(dlg, atspi, "Pattern", atspi.Role.TEXT))

        # 2. Click Images chip -> inserts FULL static image extension list -> 3 items match -> zero resize.
        img_chip = find_showing(dlg, atspi, "Images", atspi.Role.PUSH_BUTTON)
        left_click(dlg, img_chip)
        wait("3 items match status", lambda: find_showing(dlg, atspi, "3 items match", atspi.Role.LABEL) is not None)
        img_text = atspi.Text.get_text(entry, 0, -1)
        for token in ("*.png", "*.jpg", "*.webp", "*.gif", "*.svg", "*.avif"):
            assert token in img_text, f"Images chip missing full extension {token}: {img_text!r}"
        sel3 = wait("Select 3 button", lambda: find_showing(dlg, atspi, "Select 3", atspi.Role.PUSH_BUTTON))
        assert sel3.get_state_set().contains(atspi.StateType.SENSITIVE)
        assert_same_size("Images chip")

        # 3. Combine with Videos chip -> inserts full video extensions -> 4 items match -> zero resize.
        vid_chip = find_showing(dlg, atspi, "Videos", atspi.Role.PUSH_BUTTON)
        left_click(dlg, vid_chip)
        wait("4 items match status", lambda: find_showing(dlg, atspi, "4 items match", atspi.Role.LABEL) is not None)
        vid_text = atspi.Text.get_text(entry, 0, -1)
        for token in ("*.mp4", "*.mkv", "*.webm", "*.mov"):
            assert token in vid_text, f"Videos chip missing full extension {token}: {vid_text!r}"
        assert_same_size("Images + Videos chips")

        # 4. Click Audio (0 items in folder) -> still clickable, inserts full audio list -> zero resize.
        aud_chip = find_showing(dlg, atspi, "Audio", atspi.Role.PUSH_BUTTON)
        left_click(dlg, aud_chip)
        aud_text = wait(
            "Audio extensions inserted",
            lambda: next((t for t in (atspi.Text.get_text(entry, 0, -1),) if "*.mp3" in t), None),
        )
        for token in ("*.mp3", "*.flac", "*.wav", "*.ogg"):
            assert token in aud_text, f"Audio chip missing full extension {token}: {aud_text!r}"
        assert_same_size("Images + Videos + Audio chips")

        # 5. Click Folders chip -> selects 2 folders -> zero resize.
        folders_chip = find_showing(dlg, atspi, "Folders", atspi.Role.PUSH_BUTTON)
        left_click(dlg, folders_chip)
        wait("2 items match (Folders)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)
        assert_same_size("Folders chip")

        # 6. Click Archives chip (0 items in folder) -> inserts full archive list -> No items match -> zero resize.
        arc_chip = find_showing(dlg, atspi, "Archives", atspi.Role.PUSH_BUTTON)
        left_click(dlg, arc_chip)
        wait("No items match (Archives)", lambda: find_showing(dlg, atspi, "No items match", atspi.Role.LABEL) is not None)
        arc_text = atspi.Text.get_text(entry, 0, -1)
        for token in ("*.zip", "*.tar", "*.7z", "*.rar"):
            assert token in arc_text, f"Archives chip missing full extension {token}: {arc_text!r}"
        assert_same_size("Archives chip (0 matches)")

        # 7. Click report_*.pdf example -> 2 items match -> second click clears it -> re-click fills it again.
        ex_btn = wait("report_*.pdf example", lambda: find_showing(dlg, atspi, "report_*.pdf", atspi.Role.PUSH_BUTTON))
        left_click(dlg, ex_btn)
        wait("2 items match (report_*.pdf)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)
        assert_same_size("report_*.pdf example")

        left_click(dlg, ex_btn)
        wait(
            "Pattern cleared on second example click",
            lambda: atspi.Text.get_text(entry, 0, -1) == "",
        )
        wait(
            "Initial prompt restored after clearing example",
            lambda: find_showing(dlg, atspi, "Type a pattern or pick a filter", atspi.Role.LABEL) is not None,
        )
        assert_same_size("report_*.pdf example cleared on second click")

        left_click(dlg, ex_btn)
        wait("2 items match (report_*.pdf re-selected)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)
        assert_same_size("report_*.pdf example re-selected")

        regex_chk = wait("Use regular expression", lambda: find_showing(dlg, atspi, "Use regular expression", atspi.Role.CHECK_BOX))
        left_click(dlg, regex_chk)
        entry.set_text_contents("[invalid")
        wait("Invalid regex error", lambda: find_showing(dlg, atspi, "Invalid regular expression", atspi.Role.LABEL) is not None)
        sel_disabled = wait("Disabled Select on invalid regex", lambda: find_showing(dlg, atspi, "Select", atspi.Role.PUSH_BUTTON))
        assert not sel_disabled.get_state_set().contains(atspi.StateType.SENSITIVE)
        assert_same_size("Invalid regex error")

        # Valid regex matches IMG_0421.png and IMG_0422.png -> click Select 2 and verify selection.
        entry.set_text_contents(r"^IMG_\d{4}\.png$")
        wait("2 items match (regex)", lambda: find_showing(dlg, atspi, "2 items match", atspi.Role.LABEL) is not None)
        assert_same_size("Valid regex")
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

        # 8. Reopen with active selection -> Add to current selection is enabled and dialog keeps exact same size.
        press("KEY_LEFTCTRL", "KEY_S")
        dlg = wait("Dialog reopened", lambda: find(desktop, "Select by Pattern", atspi.Role.DIALOG))
        add_chk = wait(
            "Add to current selection enabled",
            lambda: find_showing(dlg, atspi, "Add to current selection", atspi.Role.CHECK_BOX),
        )
        assert add_chk.get_state_set().contains(atspi.StateType.SENSITIVE), (
            "Add to current selection should be enabled when items are selected"
        )
        assert_same_size("Reopened with active selection")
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
