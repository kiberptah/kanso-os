#!/usr/bin/env python3
"""Exercise Thunar's rename conflict dialog under private Wayfire and AT-SPI."""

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
            "timeout", "60", sys.executable, *sys.argv,
        ])

    thunar = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "thunar"
    ui = runpy.run_path(str(ROOT / "scripts/tests/test-thunar-chooser.py"))
    wait, find, atspi = ui["wait_for"], ui["find"], ui["Atspi"]
    press, click = ui["press"], ui["click"]

    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    data_home = Path.home() / ".local/share"
    os.environ["XDG_DATA_HOME"] = str(data_home)
    skel = ROOT / "configs/skel"
    shutil.copytree(skel / ".config/kanso", config / "kanso")
    shutil.copytree(skel / ".local/share/themes", data_home / "themes")

    ui["start_session"](thunar)
    folder = Path.home() / "RenameTest"
    folder.mkdir()

    src = folder / "source.aseprite"
    dst = folder / "target.aseprite"
    src.write_text("new-content", encoding="utf-8")
    dst.write_text("original-content", encoding="utf-8")

    existing_dir = folder / "existing-dir"
    existing_dir.mkdir()
    (existing_dir / "keep.txt").write_text("dir-content", encoding="utf-8")
    other = folder / "zulu.txt"
    other.write_text("other-content", encoding="utf-8")

    process = subprocess.Popen(
        [thunar, folder], cwd=Path.home(),
        env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"},
    )
    try:
        desktop = atspi.get_desktop(0)
        title = "RenameTest - Thunar"
        parent = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))
        press("KEY_LEFTCTRL", "KEY_2")

        def submit_name(new_name):
            press("KEY_F2")
            press("KEY_LEFTCTRL", "KEY_A")
            for char in new_name:
                press({".": "KEY_DOT", "-": "KEY_MINUS"}.get(char, "KEY_" + char.upper()))
            press("KEY_ENTER")

        def select_item(item_name):
            def find_item():
                win = find(desktop, title, atspi.Role.FRAME)
                if win is None:
                    return None
                return (
                    find(win, item_name, atspi.Role.TABLE_CELL)
                    or find(win, item_name, atspi.Role.ICON)
                    or find(win, item_name, atspi.Role.LIST_ITEM)
                )

            cell = wait(f"item {item_name}", find_item)
            ui["left_click"](parent, cell)

        def start_rename(item_name, new_name):
            if item_name == other.name:
                press("KEY_END")
            else:
                select_item(item_name)
            submit_name(new_name)
            conflict = wait(
                "conflict dialog",
                lambda: find(desktop, "File already exists", atspi.Role.ALERT)
                or find(desktop, "File already exists", atspi.Role.DIALOG),
            )
            cancel = find(conflict, "Cancel", atspi.Role.PUSH_BUTTON)
            assert cancel is not None, "Cancel button missing"
            wait("Cancel focused", lambda: cancel.get_state_set().contains(atspi.StateType.FOCUSED))
            return conflict

        # End selects the last file in each view. Keep it last after renaming.
        for key, view, letter in [("KEY_2", "Details", "w"), ("KEY_1", "Icon", "x"), ("KEY_3", "Compact", "y")]:
            press("KEY_LEFTCTRL", key)
            ui["expect_view"](parent, view + " view")
            press("KEY_END")
            press("KEY_F2")
            press("KEY_Q")
            assert find(desktop, f'Rename "{other.name}"', atspi.Role.DIALOG) is None
            press("KEY_ESC")
            press("KEY_F2")
            press("KEY_" + letter.upper())
            press("KEY_ENTER")
            renamed = folder / f"{letter}.txt"
            wait(f"inline rename in {view}", lambda: renamed.exists() and not other.exists())
            assert renamed.read_text() == "other-content" and not (folder / "q.txt").exists()
            other = renamed
        press("KEY_LEFTCTRL", "KEY_2")
        ui["expect_view"](parent, "Details view")
        select_item(other.name)
        press("KEY_F2")
        press("KEY_Z")
        select_item(src.name)
        wait("click away", lambda: (folder / "z.txt").exists())
        other = folder / "z.txt"

        # 1. Default action is Cancel: Enter leaves both files untouched.
        conflict = start_rename("source.aseprite", "target.aseprite")
        assert find(conflict, "Rename as New", atspi.Role.PUSH_BUTTON) is not None
        assert find(conflict, "Replace", atspi.Role.PUSH_BUTTON) is not None
        press("KEY_ENTER")
        wait(
            "conflict closed",
            lambda: find(desktop, "File already exists", atspi.Role.ALERT) is None
            and find(desktop, "File already exists", atspi.Role.DIALOG) is None
            and ui["views"]().get(title, {}).get("activated"),
        )
        assert find(desktop, "Error", atspi.Role.ALERT) is None
        assert find(desktop, "Error", atspi.Role.DIALOG) is None
        assert src.read_text(encoding="utf-8") == "new-content"
        assert dst.read_text(encoding="utf-8") == "original-content"

        # 2. Rename as New uses incremented filename and preserves target.
        conflict = start_rename("source.aseprite", "target.aseprite")
        click(conflict, "Rename as New")
        numbered = folder / "target 2.aseprite"
        wait("numbered rename", lambda: numbered.exists() and not src.exists())
        wait(
            "conflict closed after rename",
            lambda: find(desktop, "File already exists", atspi.Role.ALERT) is None
            and find(desktop, "File already exists", atspi.Role.DIALOG) is None
            and ui["views"]().get(title, {}).get("activated"),
        )
        assert numbered.read_text(encoding="utf-8") == "new-content"
        assert dst.read_text(encoding="utf-8") == "original-content"

        # 3. Replace moves existing target to Trash and renames source into place.
        # The renamed file stays selected in Thunar; F2 renames it directly.
        submit_name("target.aseprite")
        conflict = wait(
            "conflict dialog",
            lambda: find(desktop, "File already exists", atspi.Role.ALERT)
            or find(desktop, "File already exists", atspi.Role.DIALOG),
        )
        cancel = find(conflict, "Cancel", atspi.Role.PUSH_BUTTON)
        assert cancel is not None, "Cancel button missing"
        wait("Cancel focused", lambda: cancel.get_state_set().contains(atspi.StateType.FOCUSED))
        click(conflict, "Replace")
        wait(
            "replace rename",
            lambda: not numbered.exists() and dst.read_text(encoding="utf-8") == "new-content",
        )
        wait(
            "conflict closed after replace",
            lambda: find(desktop, "File already exists", atspi.Role.ALERT) is None
            and find(desktop, "File already exists", atspi.Role.DIALOG) is None
            and ui["views"]().get(title, {}).get("activated"),
        )
        trash_files = data_home / "Trash/files"
        trash_info = data_home / "Trash/info"
        trashed = wait(
            "trashed original",
            lambda: [p for p in trash_files.iterdir() if p.read_text(encoding="utf-8") == "original-content"]
            if trash_files.exists() else [],
        )
        assert len(trashed) == 1
        info_text = (trash_info / f"{trashed[0].name}.trashinfo").read_text(encoding="utf-8")
        assert "target.aseprite" in info_text

        # 4. Directory collision omits Replace and allows Rename as New.
        conflict = start_rename(other.name, existing_dir.name)
        assert find(conflict, "Replace", atspi.Role.PUSH_BUTTON) is None
        assert find(conflict, "Rename as New", atspi.Role.PUSH_BUTTON) is not None
        click(conflict, "Rename as New")
        numbered_other = folder / "existing-dir 2"
        wait("numbered dir collision", lambda: numbered_other.exists() and not other.exists())
        assert numbered_other.read_text(encoding="utf-8") == "other-content"
        assert (existing_dir / "keep.txt").read_text(encoding="utf-8") == "dir-content"

        cell = wait("folder", lambda: find(parent, existing_dir.name, atspi.Role.TABLE_CELL))
        menu = ui["right_click"](parent, cell)
        click(menu, "Rename...", atspi.Role.MENU_ITEM)
        wait("rename menu dismissed", lambda: not ui["popup"](parent))
        press("KEY_R")
        press("KEY_ENTER")
        wait("menu rename", lambda: (folder / "r/keep.txt").exists() and not existing_dir.exists())

        # The extra scroll range below the last row used to move the list
        # by 32px after GTK had positioned the editor. Check the painted
        # selection against the actual row, since the rename still succeeded.
        for index in range(40):
            (folder / f"zz-sample-{index:02}.txt").touch()
        last = wait("last row", lambda: find(parent, "zz-sample-39.txt", atspi.Role.TABLE_CELL))
        ui["test_list_bottom"](parent, last)
        row = wait("penultimate row", lambda: find(parent, "zz-sample-38.txt", atspi.Role.TABLE_CELL))
        ui["left_click"](parent, row)
        press("KEY_F2")

        def selection_on_row():
            area = ui["bounds"](row)
            origin = ui["views"]()[title]["base-geometry"]
            geometry = f'{int(origin["x"] + area.x)},{int(origin["y"] + area.y)} {area.width}x{area.height}'
            ppm = subprocess.check_output(["grim", "-g", geometry, "-t", "ppm", "-"])
            pixels = ppm.split(b"\n", 3)[3]
            stride = area.width * 3
            # A solid band at the top and bottom of the selected stem.
            lines = [y for y in range(area.height)
                     if any(color * 40 in pixels[y * stride:(y + 1) * stride] for color in accents)]
            return lines if len(lines) >= 2 else None

        accents = []
        for mode in ("dark", "light"):
            tokens = (config / f"kanso/tokens-{mode}.css").read_text().splitlines()
            token = next(line for line in tokens if line.split()[:2] == ["@define-color", "kanso_accent"])
            accents.append(bytes.fromhex(token.split()[2].strip("#;")))
        lines = wait("inline selection on the selected row at scroll end", selection_on_row)
        # The bottom margin leaves one spare pixel outside the field.
        assert lines[0] == ui["bounds"](row).height - 2 - lines[-1], lines
        press("KEY_ESC")

        print("PASS: rename conflict defaults to Cancel, supports Rename as New, trashes on Replace, and protects folders.")
        return 0
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()


if __name__ == "__main__":
    sys.exit(main())
