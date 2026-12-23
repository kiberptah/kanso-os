#!/usr/bin/env python3
"""Exercise Thunar's Open With / Set Default Application search under private Wayfire."""

from gi.repository import GLib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def find_all(root, role=None):
    matches = []
    if root is None:
        return matches
    try:
        if role is None or root.get_role() == role:
            matches.append(root)
        count = root.get_child_count()
    except GLib.Error:
        return matches
    for idx in range(count):
        try:
            child = root.get_child_at_index(idx)
        except GLib.Error:
            continue
        if child is not None:
            matches.extend(find_all(child, role))
    return matches


def type_word(press, word):
    for ch in word:
        if ch == " ":
            press("KEY_SPACE")
        else:
            press(f"KEY_{ch.upper()}")


def cell_names(tree, atspi):
    names = []
    for cell in find_all(tree, atspi.Role.TABLE_CELL):
        try:
            name = cell.get_name()
        except GLib.Error:
            continue
        if name:
            names.append(name)
    return names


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
    press, views, click, bounds = ui["press"], ui["views"], ui["click"], ui["bounds"]

    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    data_home = Path.home() / ".local/share"
    os.environ["XDG_DATA_HOME"] = str(data_home)
    skel = ROOT / "configs/skel"
    shutil.copytree(skel / ".config/kanso", config / "kanso")
    shutil.copytree(skel / ".local/share/themes", data_home / "themes")

    apps_dir = data_home / "applications"
    apps_dir.mkdir(parents=True, exist_ok=True)
    marker = Path.home() / "launched.txt"
    launcher_script = Path.home() / "fake-atelier.sh"
    launcher_script.write_text(f"#!/bin/sh\nprintf '%s\\n' \"$@\" > {marker}\n", encoding="utf-8")
    launcher_script.chmod(0o755)

    (apps_dir / "kanso-test-atelier.desktop").write_text(
        "[Desktop Entry]\n"
        "Type=Application\n"
        "Name=Pixel Atelier\n"
        "Comment=Pixel art editor\n"
        "Keywords=sprite;aseprite;pixel;\n"
        f"Exec={launcher_script} %f\n",
        encoding="utf-8",
    )
    (apps_dir / "kanso-test-vector.desktop").write_text(
        "[Desktop Entry]\n"
        "Type=Application\n"
        "Name=Vector Studio\n"
        "Comment=Scalable vector drawing\n"
        "Keywords=svg;bezier;\n"
        "Exec=/usr/bin/true %f\n",
        encoding="utf-8",
    )

    if len(sys.argv) > 2:
        # The disposable bus has no systemd user manager. Preserve the argv after --.
        launcher = Path(sys.argv[2]).resolve()
        assert all((launcher / name).is_file() for name in ("kanso-launcher", "kanso-launcher-daemon"))
        scope = runtime / "systemd-run"
        scope.write_text('#!/bin/sh\nset -eu\nwhile [ "$1" != -- ]; do shift; done\nshift\nexec "$@"\n')
        scope.chmod(0o700)
        os.environ["PATH"] = f"{runtime}:{launcher}:{os.environ['PATH']}"
    ui["start_session"](thunar)
    if len(sys.argv) > 2:
        ui["launch"]("kanso-launcher-daemon", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    folder = Path.home() / "Art"
    folder.mkdir()
    sample = folder / "first chal.aseprite"
    sample.write_bytes(b"aseprite-test")

    process = subprocess.Popen(
        [thunar, folder],
        cwd=Path.home(),
        env={**os.environ, "NO_AT_BRIDGE": "0", "GTK_USE_PORTAL": "1", "G_DEBUG": "fatal-criticals"},
    )
    try:
        desktop = atspi.get_desktop(0)
        title = "Art - Thunar"
        parent = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))

        # Select the .aseprite file and press Enter to trigger Set Default Application.
        sample_node = wait("sample file visible", lambda: find(parent, sample.name))
        ui["left_click"](parent, sample_node)
        press("KEY_ENTER")

        dialog = wait(
            "Set Default Application",
            lambda: find(desktop, "Set Default Application", atspi.Role.DIALOG),
        )
        search = wait(
            "search entry",
            lambda: next(iter(find_all(dialog, atspi.Role.TEXT)), None),
        )
        tree = wait(
            "app tree",
            lambda: find(dialog, None, atspi.Role.TREE_TABLE) or find(dialog, None, atspi.Role.TABLE),
        )
        open_btn = find(dialog, "Open", atspi.Role.PUSH_BUTTON)
        assert open_btn is not None

        # Search sits above the application list and receives initial focus.
        s_rect = bounds(search)
        t_rect = bounds(tree)
        assert s_rect.y + s_rect.height <= t_rect.y + 4, (s_rect, t_rect)
        wait("search focused initially", lambda: search.get_state_set().contains(atspi.StateType.FOCUSED))
        assert not open_btn.get_state_set().contains(atspi.StateType.SENSITIVE)

        initial_height = views()["Set Default Application"]["base-geometry"]["height"]

        # Both synthetic apps appear before filtering.
        wait("initial apps", lambda: "Pixel Atelier" in cell_names(tree, atspi) and "Vector Studio" in cell_names(tree, atspi))

        # Multi-token keyword + name match filters live and auto-selects the match.
        type_word(press, "sprite")
        wait(
            "filtered to Pixel Atelier",
            lambda: "Pixel Atelier" in cell_names(tree, atspi)
            and "Vector Studio" not in cell_names(tree, atspi)
            and "None available" not in cell_names(tree, atspi),
        )
        wait("Open enabled after match", lambda: open_btn.get_state_set().contains(atspi.StateType.SENSITIVE))

        # Escape clears non-empty search without closing the dialog.
        press("KEY_ESC")
        wait("search cleared", lambda: atspi.Text.get_text(search, 0, -1) == "")
        wait("full list restored", lambda: "Vector Studio" in cell_names(tree, atspi))
        assert find(desktop, "Set Default Application", atspi.Role.DIALOG) is not None
        wait("Open disabled after clear", lambda: not open_btn.get_state_set().contains(atspi.StateType.SENSITIVE))

        # Unmatched query shows empty state without resizing the dialog, and Clear Search recovers.
        type_word(press, "zzznomatch")
        wait("empty state shown", lambda: find(dialog, "No matching applications", atspi.Role.LABEL))
        assert abs(views()["Set Default Application"]["base-geometry"]["height"] - initial_height) <= 4
        click(dialog, "Clear Search", atspi.Role.PUSH_BUTTON)
        wait("recovered from empty state", lambda: atspi.Text.get_text(search, 0, -1) == "" and "Pixel Atelier" in cell_names(tree, atspi))
        wait("search refocused", lambda: search.get_state_set().contains(atspi.StateType.FOCUSED))

        # Expanding custom command disables search; collapsing re-enables it.
        click(dialog, "Use a custom command:", atspi.Role.TOGGLE_BUTTON)
        wait("search insensitive", lambda: not search.get_state_set().contains(atspi.StateType.SENSITIVE))
        click(dialog, "Use a custom command:", atspi.Role.TOGGLE_BUTTON)
        wait("search sensitive again", lambda: search.get_state_set().contains(atspi.StateType.SENSITIVE))

        # Ctrl+F focuses search, Down moves into tree, Ctrl+F returns, Enter accepts match.
        press("KEY_LEFTCTRL", "KEY_F")
        wait("search focused via Ctrl+F", lambda: search.get_state_set().contains(atspi.StateType.FOCUSED))
        type_word(press, "atelier")
        wait("atelier filtered", lambda: "Pixel Atelier" in cell_names(tree, atspi))
        press("KEY_DOWN")
        wait("tree focused via Down", lambda: tree.get_state_set().contains(atspi.StateType.FOCUSED))
        press("KEY_LEFTCTRL", "KEY_F")
        wait("search refocused via Ctrl+F", lambda: search.get_state_set().contains(atspi.StateType.FOCUSED))
        press("KEY_ENTER")

        wait("dialog closed on Enter", lambda: "Set Default Application" not in views())
        wait("selected app launched", lambda: marker.is_file() and sample.name in marker.read_text(encoding="utf-8"))

        # Verify empty-search Escape cancels the dialog via right-click -> Open With -> Open With Other Application...
        sample_node = wait("sample file visible 2", lambda: find(parent, sample.name))
        ui["right_click"](parent, sample_node)
        open_with_menu = find(desktop, "Open With", atspi.Role.MENU)
        if open_with_menu is not None:
            ui["point_at"](open_with_menu, open_with_menu)
        click(desktop, "Open With Other Application...", atspi.Role.MENU_ITEM)
        dialog2 = wait("Open With", lambda: find(desktop, "Open With", atspi.Role.DIALOG))
        search2 = wait("search entry 2", lambda: next(iter(find_all(dialog2, atspi.Role.TEXT)), None))
        wait("search 2 focused", lambda: search2.get_state_set().contains(atspi.StateType.FOCUSED))
        press("KEY_ESC")
        wait("Open With closed on empty Escape", lambda: "Open With" not in views())

        if len(sys.argv) > 2:
            marker.unlink()
            binary = Path.home() / "Local Editor"
            launcher_script.rename(binary)
            ui["right_click"](parent, sample_node)
            click(desktop, "Open With Other Application...", atspi.Role.MENU_ITEM)
            chooser = wait("Open With", lambda: find(desktop, "Open With", atspi.Role.DIALOG))
            for action in ("Cancel", "Add"):
                ui["left_click"](chooser, find(chooser, "Add Application…", atspi.Role.BUTTON))
                wait("picker", lambda: "Select an Application" in views())
                picker = wait("file picker", lambda: find(desktop, "Select an Application"))
                target = wait("executable", lambda: find(picker, binary.name))
                ui["left_click"](picker, target)
                press("KEY_ENTER")
                wait("review window", lambda: "Add to Launcher" in views())
                review = wait("review", lambda: find(desktop, "Add to Launcher", atspi.Role.FRAME))
                assert find(review, "image/x-aseprite", atspi.Role.TEXT)
                subprocess.run(["kanso-launcher", "status"], check=True, timeout=3)
                click(review, action)
                wait("review closed", lambda: "Add to Launcher" not in views())
                wait("chooser ready", lambda: chooser.get_state_set().contains(atspi.StateType.SENSITIVE))
                assert not marker.exists()
                if action == "Cancel":
                    assert not list(apps_dir.glob("kanso-shortcut-*.desktop"))
            wait("app listed", lambda: find(chooser, binary.name, atspi.Role.TABLE_CELL))
            click(chooser, "Open")
            wait("registered handler", lambda: marker.exists() and marker.read_text().strip() == str(sample))
            desktop_file, = apps_dir.glob("kanso-shortcut-*.desktop")
            subprocess.run(["desktop-file-validate", desktop_file], check=True)
            assert "MimeType=image/x-aseprite;" in desktop_file.read_text()
            marker.unlink()
            second = folder / "-$HOME %F ; sample.aseprite"
            second.touch()
            subprocess.run(["gio", "launch", desktop_file, sample, second], check=True)
            wait("literal files", lambda: marker.exists() and marker.read_text().splitlines() == [str(sample), str(second)])
            print("PASS: handler review, cancellation, selection and file forwarding")

        print("PASS: chooser dialog search focus, live filtering, empty state, shortcuts, and launch verified.")
        return 0
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()


if __name__ == "__main__":
    sys.exit(main())
