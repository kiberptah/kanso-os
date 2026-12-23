#!/usr/bin/env python3
"""Exercise Thunar's inline left-column drill-down menu above Places under private Wayfire."""

from gi.repository import GLib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
TOP_MENUS = ("File", "Edit", "View", "Go", "Bookmarks", "Help")


def find_showing(root, atspi, name, role=None, min_y=None):
    if root is None:
        return None
    try:
        node_role = root.get_role()
        node_name = root.get_name()
        if (role is None or node_role == role) and node_name == name:
            if root.get_state_set().contains(atspi.StateType.SHOWING):
                if min_y is None:
                    return root
                rect = root.get_extents(atspi.CoordType.WINDOW)
                if rect.y >= min_y:
                    return root
        count = root.get_child_count()
    except GLib.Error:
        return None
    for idx in range(count):
        try:
            child = root.get_child_at_index(idx)
        except GLib.Error:
            continue
        match = find_showing(child, atspi, name, role, min_y=min_y)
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
    left_click, bounds, press = ui["left_click"], ui["bounds"], ui["press"]

    config = Path(os.environ["XDG_CONFIG_HOME"])
    (Path.home() / ".config").symlink_to(config)
    data_home = Path.home() / ".local/share"
    os.environ["XDG_DATA_HOME"] = str(data_home)
    skel = ROOT / "configs/skel"
    shutil.copytree(skel / ".config/kanso", config / "kanso")
    shutil.copytree(skel / ".local/share/themes", data_home / "themes")

    ui["start_session"](thunar)

    subprocess.run(
        [
            "xfconf-query", "-c", "thunar", "-p", "/last-toolbar-items", "-s",
            "menu:1,open-home:0,back:1,forward:1,open-parent:0,reload:1,new-tab:1,"
            "new-window:0,toggle-split-view:0,undo:0,redo:0,zoom-out:0,zoom-in:0,"
            "zoom-reset:0,view-as-icons:0,view-as-detailed-list:0,"
            "view-as-compact-list:0,view-switcher:0,location-bar:1,search:1,image-preview:1",
        ],
        check=False,
    )

    folder = Path.home() / "SidepaneMenuTest"
    folder.mkdir()
    (folder / "visible.txt").write_text("hello\n", encoding="utf-8")
    (folder / ".hidden-file").write_text("secret\n", encoding="utf-8")

    process = subprocess.Popen(
        [thunar, str(folder)],
        cwd=Path.home(),
        env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"},
    )
    try:
        desktop = atspi.get_desktop(0)
        title = "SidepaneMenuTest - Thunar"
        win = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))
        places = wait("Places row", lambda: find_showing(win, atspi, "Places"))
        menu_btn = wait("Menu toggle", lambda: find_showing(win, atspi, "Menu", atspi.Role.TOGGLE_BUTTON))

        time.sleep(0.25)
        places_closed = bounds(places)
        assert not menu_btn.get_state_set().contains(atspi.StateType.CHECKED), "Menu button should start unchecked"
        assert find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None, "Inline menu should start collapsed"

        # 1. Open inline left-column menu via toolbar toggle button.
        left_click(win, menu_btn)
        wait("Menu toggle checked", lambda: menu_btn.get_state_set().contains(atspi.StateType.CHECKED))
        items = {}
        for label in TOP_MENUS:
            items[label] = wait(
                f"{label} root row",
                lambda name=label: find_showing(win, atspi, name, atspi.Role.PUSH_BUTTON),
            )

        # Wait for the 180 ms slide-down reveal to settle.
        time.sleep(0.35)
        places_open = bounds(places)
        assert places_open.y > places_closed.y + 120, (
            f"Places should slide smoothly below inline menu: before={places_closed.y}, after={places_open.y}"
        )

        # Verify vertical stacking inside the left column strictly above Places.
        prev_bottom = -1
        for label in TOP_MENUS:
            rect = bounds(items[label])
            assert rect.width >= 100 and rect.height >= 20, f"Unexpected geometry for {label}: {rect.width}x{rect.height}"
            assert rect.y >= prev_bottom - 2, f"{label} should stack below previous item"
            assert rect.y + rect.height <= places_open.y, f"{label} must sit above Places ({rect.y + rect.height} <= {places_open.y})"
            prev_bottom = rect.y + rect.height

        # 2. Click View to drill down smoothly inline (with View gliding to top header).
        left_click(win, items["View"])
        back_view = wait(
            "Back from View header",
            lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON),
        )
        show_hidden = wait(
            "Show Hidden Files row",
            lambda: find_showing(win, atspi, "Show Hidden Files", atspi.Role.PUSH_BUTTON),
        )
        time.sleep(0.35)
        places_sub = bounds(places)
        assert bounds(back_view).y < bounds(show_hidden).y < places_sub.y, (
            "Drilled-down View header and items must sit inline above Places"
        )
        assert find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None, (
            "Root items should be replaced by the View subpage"
        )

        # 3. Activate Show Hidden Files toggle -> updates live in place WITHOUT collapsing drawer!
        left_click(win, show_hidden)
        wait("Hidden file appears", lambda: find_showing(win, atspi, ".hidden-file") is not None)
        time.sleep(0.15)
        assert menu_btn.get_state_set().contains(atspi.StateType.CHECKED), "Toggle item should keep inline menu open"
        wait(
            "Still on View subpage after toggle",
            lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON) is not None,
        )

        # 4. Drill into nested submenu (View -> Side Pane), then step back via Escape level by level.
        side_pane_row = wait(
            "Side Pane submenu row",
            lambda: find_showing(win, atspi, "Side Pane", atspi.Role.PUSH_BUTTON),
        )
        left_click(win, side_pane_row)
        wait(
            "Back from Side Pane header",
            lambda: find_showing(win, atspi, "Back from Side Pane", atspi.Role.PUSH_BUTTON),
        )
        wait(
            "Shortcuts toggle inside Side Pane",
            lambda: find_showing(win, atspi, "Shortcuts", atspi.Role.PUSH_BUTTON),
        )
        time.sleep(0.35)

        # First Escape returns from Side Pane -> View.
        press("KEY_ESC")
        wait(
            "Returned to View subpage",
            lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON),
        )
        time.sleep(0.3)

        # Second Escape returns from View -> Root categories.
        press("KEY_ESC")
        wait(
            "Returned to root categories",
            lambda: find_showing(win, atspi, "View", atspi.Role.PUSH_BUTTON),
        )
        assert menu_btn.get_state_set().contains(atspi.StateType.CHECKED), "Returning to root should keep inline menu open"
        time.sleep(0.3)

        # Third Escape collapses the inline menu smoothly back above Places.
        press("KEY_ESC")
        wait("Menu button unchecked on root Escape", lambda: not menu_btn.get_state_set().contains(atspi.StateType.CHECKED))
        wait("Inline menu collapsed", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None)
        time.sleep(0.25)
        places_after_esc = bounds(places)
        assert abs(places_after_esc.y - places_closed.y) <= 2, (
            f"Places did not return to top after Escape: expected {places_closed.y}, got {places_after_esc.y}"
        )

        # 5. Reopen, drill into View, click header back button, then drill into View -> Reload (normal command auto-collapses).
        left_click(win, menu_btn)
        view_item = wait("View showing again", lambda: find_showing(win, atspi, "View", atspi.Role.PUSH_BUTTON))
        time.sleep(0.3)
        left_click(win, view_item)
        back_view = wait("Back from View again", lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON))
        time.sleep(0.3)
        left_click(win, back_view)
        view_item = wait("Returned to root via Back header", lambda: find_showing(win, atspi, "View", atspi.Role.PUSH_BUTTON))
        time.sleep(0.3)
        left_click(win, view_item)
        back_view = wait("Back from View for command", lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON))
        time.sleep(0.3)
        reload_row = wait(
            "Reload command row",
            lambda: find_showing(win, atspi, "Reload", atspi.Role.PUSH_BUTTON, min_y=bounds(back_view).y + 10),
        )
        left_click(win, reload_row)
        wait("Menu auto-collapsed after command", lambda: not menu_btn.get_state_set().contains(atspi.StateType.CHECKED))
        wait("Subpage hidden after command", lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON) is None)
        time.sleep(0.25)
        assert abs(bounds(places).y - places_closed.y) <= 2

        # 6. Next open resets cleanly to root level; Menu toggle closes directly.
        left_click(win, menu_btn)
        wait("File showing on next open (reset to root)", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is not None)
        time.sleep(0.25)
        left_click(win, menu_btn)
        wait("Menu unchecked on toggle close", lambda: not menu_btn.get_state_set().contains(atspi.StateType.CHECKED))
        wait("File hidden on toggle close", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None)

        # 7. Hidden sidepane (F9): Menu still opens cleanly in temporary left column and closes cleanly.
        press("KEY_F9")
        wait("Places hidden by F9", lambda: find_showing(win, atspi, "Places") is None)
        left_click(win, menu_btn)
        file_temp = wait("File shown while sidepane hidden", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON))
        time.sleep(0.3)
        assert bounds(file_temp).width >= 100
        assert find_showing(win, atspi, "Places") is None, "Places should remain hidden when F9 hid the sidepane"
        press("KEY_ESC")
        wait("Temporary menu closed by Escape", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None)
        press("KEY_F9")
        places_restored = wait("Places restored by F9", lambda: find_showing(win, atspi, "Places"))
        time.sleep(0.2)
        assert abs(bounds(places_restored).y - places_closed.y) <= 2

        # 8. Enabling horizontal Menubar (Ctrl+M) automatically closes the inline sidepane menu.
        left_click(win, menu_btn)
        wait("Menu open before Ctrl+M", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is not None)
        time.sleep(0.25)
        press("KEY_LEFTCTRL", "KEY_M")
        wait("Menu toggle hidden when menubar shown", lambda: find_showing(win, atspi, "Menu", atspi.Role.TOGGLE_BUTTON) is None)
        time.sleep(0.3)
        press("KEY_LEFTCTRL", "KEY_M")
        menu_btn = wait("Menu toggle restored", lambda: find_showing(win, atspi, "Menu", atspi.Role.TOGGLE_BUTTON))
        assert not menu_btn.get_state_set().contains(atspi.StateType.CHECKED)
        assert find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None

        # 9. Verify reduced-motion (gtk-enable-animations=0) opens, drills down, and closes cleanly.
        subprocess.run(
            ["gsettings", "set", "org.gnome.desktop.interface", "enable-animations", "false"],
            check=False,
        )
        settings_ini = config / "gtk-3.0/settings.ini"
        settings_text = settings_ini.read_text(encoding="utf-8")
        if "gtk-enable-animations" in settings_text:
            settings_text = settings_text.replace("gtk-enable-animations=1", "gtk-enable-animations=0")
        else:
            settings_text = settings_text.rstrip() + "\ngtk-enable-animations=0\n"
        settings_ini.write_text(settings_text, encoding="utf-8")

        process.terminate()
        process.wait(timeout=5)
        process = subprocess.Popen(
            [thunar, str(folder)],
            cwd=Path.home(),
            env={**os.environ, "NO_AT_BRIDGE": "0", "G_DEBUG": "fatal-criticals"},
        )
        win = wait(title, lambda: find(desktop, title, atspi.Role.FRAME))
        places = wait("Places row (reduced motion)", lambda: find_showing(win, atspi, "Places"))
        menu_btn = wait("Menu toggle (reduced motion)", lambda: find_showing(win, atspi, "Menu", atspi.Role.TOGGLE_BUTTON))
        time.sleep(0.2)
        places_rm_closed = bounds(places)
        left_click(win, menu_btn)
        view_rm = wait("View showing (reduced motion)", lambda: find_showing(win, atspi, "View", atspi.Role.PUSH_BUTTON))
        wait("Places shifted (reduced motion)", lambda: bounds(places).y > places_rm_closed.y + 120)
        left_click(win, view_rm)
        wait("Back from View (reduced motion)", lambda: find_showing(win, atspi, "Back from View", atspi.Role.PUSH_BUTTON))
        press("KEY_ESC")
        wait("Root restored (reduced motion)", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is not None)
        press("KEY_ESC")
        wait("File hidden (reduced motion)", lambda: find_showing(win, atspi, "File", atspi.Role.PUSH_BUTTON) is None)
        wait("Places restored (reduced motion)", lambda: abs(bounds(places).y - places_rm_closed.y) <= 2)

        print("PASS: Thunar inline left-column drill-down menu verified under private Wayfire.")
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
