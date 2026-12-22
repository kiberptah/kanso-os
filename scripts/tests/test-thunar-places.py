#!/usr/bin/env python3
"""Exercise Thunar's unified Places reordering, renaming, and removal on headless Wayfire.

Usage: scripts/tests/test-thunar-places.py [path-to-thunar]
Requires Kanso's Wayfire, python-gobject, xfconf-query, and AT-SPI.
"""

from __future__ import annotations

import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if len(sys.argv) > 2:
        raise SystemExit(__doc__)
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "120", sys.executable, *sys.argv,
        ]))

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

V = GLib.Variant
children: list[subprocess.Popen] = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]


def wayfire(method: str, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


def views():
    return {v["title"]: v for v in wayfire("window-rules/list-views") if v["mapped"]}


def launch(*argv, log=None, **env):
    process = subprocess.Popen(argv, env={**os.environ, **env}, cwd=Path.home(), stdout=log, stderr=log)
    children.append(process)
    return process


def wait_for(what: str, condition, timeout_s: float = 8.0):
    context = GLib.MainContext.default()
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        for proc in list(children):
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args} exited with {proc.returncode} during {what}")
        while context.iteration(False):
            pass
        result = condition()
        if result:
            return result
        time.sleep(0.03)
    raise RuntimeError(f"Timed out waiting for {what}")


def start_session():
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(skel / folder, dst)

    home = Path.home()
    for d in ("Desktop", "Downloads", "Projects", "Music", "Notes"):
        (home / d).mkdir(exist_ok=True)
    (config / "user-dirs.dirs").write_text('XDG_DESKTOP_DIR="$HOME/Desktop"\n', encoding="utf-8")
    bookmarks = config / "gtk-3.0/bookmarks"
    bookmarks.write_text(
        f"{(home / 'Downloads').as_uri()}\n{(home / 'Projects').as_uri()}\n",
        encoding="utf-8",
    )

    wayfire_ini = RUNTIME / "wayfire.ini"
    wayfire_ini.write_text("""[core]
plugins = autostart ipc ipc-rules stipc grid
xwayland = false
[grid]
type = none
[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""", encoding="utf-8")
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as log:
        launch(
            "wayfire", "-c", str(wayfire_ini), log=log,
            WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
            WLR_RENDERER="gles2",
            WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"),
        )
        wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)
    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()

    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    def has_owner(name: str):
        wait_for(name, lambda: bus.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "NameHasOwner", V("(s)", (name,)), None, Gio.DBusCallFlags.NONE, 1500)[0])

    has_owner("org.a11y.atspi.Registry")
    Atspi.init()
    return bus, bookmarks


def find(root, name=None, role=None):
    if (role is None or root.get_role() == role) and (name is None or root.get_name() == name):
        return root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child and (match := find(child, name, role)):
            return match
    return None


def find_all(root, role):
    out = []
    if root.get_role() == role:
        out.append(root)
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child:
            out.extend(find_all(child, role))
    return out


def cell_label(row_cell) -> str:
    name = row_cell.get_name() or ""
    if name:
        return name
    for i in range(row_cell.get_child_count()):
        sub = row_cell.get_child_at_index(i)
        if sub and (sub.get_name() or ""):
            return sub.get_name()
    return ""


def find_shortcuts_tree(window):
    for tree in find_all(window, Atspi.Role.TREE_TABLE) + find_all(window, Atspi.Role.TABLE):
        names = []
        for i in range(tree.get_child_count()):
            c = tree.get_child_at_index(i)
            if c and c.get_role() == Atspi.Role.TABLE_CELL:
                lbl = cell_label(c)
                if lbl:
                    names.append(lbl)
        if any(x in names for x in ("Places", "Devices", "Network", "File System", "Computer")):
            return tree
    return None


def sidebar_rows(window) -> list[str]:
    tree = wait_for("shortcuts tree", lambda: find_shortcuts_tree(window))
    rows = []
    for i in range(tree.get_child_count()):
        c = tree.get_child_at_index(i)
        if c and c.get_role() == Atspi.Role.TABLE_CELL:
            lbl = cell_label(c)
            if lbl:
                rows.append(lbl)
    return rows


def places_rows(window) -> list[str]:
    rows = sidebar_rows(window)
    if "Places" not in rows:
        return []
    start = rows.index("Places") + 1
    end = len(rows)
    for stop in ("Recent", "Devices", "Network"):
        if stop in rows[start:]:
            end = min(end, rows.index(stop, start))
    return rows[start:end]


def find_sidebar_cell(window, name: str):
    tree = find_shortcuts_tree(window)
    if not tree:
        return None
    for i in range(tree.get_child_count()):
        c = tree.get_child_at_index(i)
        if c and c.get_role() == Atspi.Role.TABLE_CELL and cell_label(c) == name:
            return c
    return None


def find_view_cell(window, name: str):
    sidebar = find_shortcuts_tree(window)
    for tree in find_all(window, Atspi.Role.TREE_TABLE) + find_all(window, Atspi.Role.TABLE):
        if tree == sidebar:
            continue
        cell = find(tree, name, Atspi.Role.TABLE_CELL)
        if cell is not None:
            return cell
    return None


def bounds(item):
    return Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW)


def view_origin(window):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    return v["base-geometry"]


def cell_point(window, item, y_frac: float = 0.5):
    origin = view_origin(window)
    area = bounds(item)
    if not area.width:
        area = bounds(item.get_parent())
    return origin["x"] + area.x + area.width / 2, origin["y"] + area.y + area.height * y_frac


def popup(window):
    app = window.get_parent()
    for i in range(app.get_child_count()):
        child = app.get_child_at_index(i)
        if not child or child.get_role() != Atspi.Role.WINDOW:
            continue
        if not child.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        if find(child, None, Atspi.Role.MENU) is not None:
            return child
    return None


def right_click_point(window, x: float, y: float):
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="full")
    return wait_for("context menu", lambda: popup(window))


def right_click_cell(window, name: str):
    cell = wait_for(f"sidebar cell {name}", lambda: find_sidebar_cell(window, name))
    x, y = cell_point(window, cell, 0.5)
    return right_click_point(window, x, y)


def press(*keys: str):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def drag_points(sx: float, sy: float, dx: float, dy: float, *, via=()):
    wayfire("stipc/move_cursor", x=sx, y=sy)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
    steps = 16
    for step in range(1, steps + 1):
        t = step / steps
        wayfire("stipc/move_cursor", x=sx + (dx - sx) * t, y=sy + (dy - sy) * t)
        time.sleep(0.025)
    for x, y in via:
        wayfire("stipc/move_cursor", x=x, y=y)
        time.sleep(0.05)
    if via:
        wayfire("stipc/move_cursor", x=dx, y=dy)
    time.sleep(0.08)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
    time.sleep(0.15)


def drag_sidebar_row(window, src_name: str, dst_name: str, y_frac: float):
    src_cell = wait_for(f"src cell {src_name}", lambda: find_sidebar_cell(window, src_name))
    dst_cell = wait_for(f"dst cell {dst_name}", lambda: find_sidebar_cell(window, dst_name))
    sx, sy = cell_point(window, src_cell, 0.5)
    dx, dy = cell_point(window, dst_cell, y_frac)
    drag_points(sx, sy, dx, dy)


def click_menu_item(menu, label: str, role=Atspi.Role.MENU_ITEM):
    item = wait_for(f"menu item {label}", lambda: find(menu, label, role))
    assert Atspi.Action.do_action(item, 0), f"failed to activate {label}"
    wait_for("menu closed", lambda: not menu.get_state_set().contains(Atspi.StateType.SHOWING))


def open_visibility_places_submenu(window, target_cell_name: str | None = "Places"):
    if target_cell_name is not None:
        menu = right_click_cell(window, target_cell_name)
    else:
        tree = wait_for("shortcuts tree", lambda: find_shortcuts_tree(window))
        origin = view_origin(window)
        area = bounds(tree)
        menu = right_click_point(window, origin["x"] + area.x + area.width / 2, origin["y"] + area.y + area.height - 16)
    places_menu = wait_for("Places visibility submenu", lambda: find(menu, "Places", Atspi.Role.MENU))
    return menu, places_menu


def xfconf_list(prop: str) -> list[str]:
    proc = subprocess.run(
        ["xfconf-query", "-c", "thunar", "-p", prop],
        text=True, capture_output=True,
    )
    if proc.returncode != 0:
        return []
    return [ln for ln in proc.stdout.splitlines() if ln and not ln.startswith("Value is an array with")]


def find_thunar_window(desktop, title_substr: str):
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if not app or "thunar" not in (app.get_name() or "").lower():
            continue
        for j in range(app.get_child_count()):
            win = app.get_child_at_index(j)
            if win and win.get_role() == Atspi.Role.FRAME and title_substr in (win.get_name() or ""):
                return win
    return None


def launch_thunar(thunar_bin: str, desktop, directory: Path):
    proc = launch(thunar_bin, str(directory), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    win = wait_for("Thunar window", lambda: find_thunar_window(desktop, directory.name))
    wait_for("Places loaded", lambda: "Projects" in places_rows(win))
    return proc, win


def quit_proc(proc: subprocess.Popen):
    if proc in children:
        children.remove(proc)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    assert proc.returncode in (0, -15), f"Unexpected exit code {proc.returncode}"


def main():
    thunar_bin = sys.argv[1] if len(sys.argv) == 2 else "thunar"
    _, bookmarks = start_session()
    desktop = Atspi.get_desktop(0)
    home = Path.home()
    home_name = home.name

    proc, win = launch_thunar(thunar_bin, desktop, home)

    # 1. Initial Places order (Recent now lives in its own category with Recent Files on top)
    initial = places_rows(win)
    expected_initial = ["Computer", home_name, "Desktop", "Trash", "Downloads", "Projects"]
    assert initial == expected_initial, (initial, expected_initial)

    # 2. Context menu on EVERY default place has Remove Shortcut & Rename Shortcut
    for item_name in ("Computer", home_name, "Desktop", "Trash", "Downloads"):
        menu = right_click_cell(win, item_name)
        assert find(menu, "Remove Shortcut", Atspi.Role.MENU_ITEM), f"Missing Remove Shortcut on {item_name}"
        assert find(menu, "Rename Shortcut", Atspi.Role.MENU_ITEM), f"Missing Rename Shortcut on {item_name}"
        press("KEY_ESC")
        wait_for("menu dismissed", lambda: popup(win) is None)

    # 3. Drop an external folder from the file view directly ABOVE Computer (very top of Places)
    notes_cell = wait_for("Notes in view", lambda: find_view_cell(win, "Notes"))
    comp_cell = wait_for("Computer in sidebar", lambda: find_sidebar_cell(win, "Computer"))
    sx, sy = cell_point(win, notes_cell, 0.5)
    dx, dy = cell_point(win, comp_cell, 0.08)
    drag_points(sx, sy, dx, dy)
    wait_for("Notes dropped above Computer", lambda: places_rows(win)[0] == "Notes")
    assert places_rows(win) == ["Notes", *expected_initial], places_rows(win)
    click_menu_item(right_click_cell(win, "Notes"), "Remove Shortcut")
    wait_for("Notes removed", lambda: "Notes" not in places_rows(win))

    # The ghost leaves the source intact. A center drop moves it instead.
    assert (home / "Notes").is_dir()
    notes_cell = wait_for("Notes in view", lambda: find_view_cell(win, "Notes"))
    desktop_cell = wait_for("Desktop target", lambda: find_sidebar_cell(win, "Desktop"))
    # Reverse direction between two insertion slots, then release while
    # the last gap is closing. The center must still resolve to Desktop.
    trash_cell = wait_for("Trash target", lambda: find_sidebar_cell(win, "Trash"))
    drag_points(
        *cell_point(win, notes_cell, 0.5), *cell_point(win, desktop_cell, 0.5),
        via=(cell_point(win, trash_cell, 0.04), cell_point(win, desktop_cell, 0.04)),
    )
    wait_for("Notes moved into Desktop", lambda: (home / "Desktop/Notes").is_dir())
    assert not (home / "Notes").exists()
    assert places_rows(win) == expected_initial, places_rows(win)

    # 4. Drag-and-drop reorder across default places and user bookmarks
    drag_sidebar_row(win, "Downloads", "Computer", 0.2)
    wait_for("Downloads at top", lambda: places_rows(win)[0] == "Downloads")
    assert places_rows(win) == ["Downloads", "Computer", home_name, "Desktop", "Trash", "Projects"], places_rows(win)

    drag_sidebar_row(win, "Computer", "Projects", 0.85)
    wait_for("Computer at bottom", lambda: places_rows(win)[-1] == "Computer")
    assert places_rows(win) == ["Downloads", home_name, "Desktop", "Trash", "Projects", "Computer"], places_rows(win)

    drag_sidebar_row(win, "Trash", home_name, 0.2)
    wait_for("Trash above Home", lambda: places_rows(win)[1] == "Trash")
    reordered = ["Downloads", "Trash", home_name, "Desktop", "Projects", "Computer"]
    assert places_rows(win) == reordered, places_rows(win)

    # Verify gtk-3.0/bookmarks stays clean (no built-in URIs leaked into it)
    bm_text = bookmarks.read_text(encoding="utf-8")
    for forbidden in ("computer:///", "trash:///", "recent:///", f"{home.as_uri()}\n", f"{(home / 'Desktop').as_uri()}"):
        assert forbidden not in bm_text, f"Built-in URI leaked into gtk-3.0/bookmarks: {bm_text!r}"
    assert xfconf_list("/places-order") == [
        (home / "Downloads").as_uri(),
        "trash:///",
        home.as_uri(),
        (home / "Desktop").as_uri(),
        (home / "Projects").as_uri(),
        "computer:///",
    ], xfconf_list("/places-order")

    # 5. Delete default places via Remove Shortcut & re-add via Places visibility context menu;
    #    built-in defaults must reset back to their original default slot at the top.
    click_menu_item(right_click_cell(win, "Computer"), "Remove Shortcut")
    wait_for("Computer removed", lambda: "Computer" not in places_rows(win))
    click_menu_item(right_click_cell(win, "Trash"), "Remove Shortcut")
    wait_for("Trash removed", lambda: "Trash" not in places_rows(win))
    click_menu_item(right_click_cell(win, "Desktop"), "Remove Shortcut")
    wait_for("Desktop removed", lambda: "Desktop" not in places_rows(win))
    assert places_rows(win) == ["Downloads", home_name, "Projects"], places_rows(win)

    # Computer was moved to the bottom before removal; restoring it resets it to the top slot (index 0)
    _, places_sub = open_visibility_places_submenu(win, "Places")
    comp_chk = wait_for("Computer check item", lambda: find(places_sub, "Computer", Atspi.Role.CHECK_MENU_ITEM))
    assert not comp_chk.get_state_set().contains(Atspi.StateType.CHECKED)
    trash_chk = wait_for("Trash check item", lambda: find(places_sub, "Trash", Atspi.Role.CHECK_MENU_ITEM))
    assert not trash_chk.get_state_set().contains(Atspi.StateType.CHECKED)
    desk_chk = wait_for("Desktop check item", lambda: find(places_sub, "Desktop", Atspi.Role.CHECK_MENU_ITEM))
    assert not desk_chk.get_state_set().contains(Atspi.StateType.CHECKED)
    assert Atspi.Action.do_action(comp_chk, 0)
    wait_for("Computer restored to top", lambda: places_rows(win) == ["Computer", "Downloads", home_name, "Projects"])

    # Trash was moved above Home before removal; restoring it via empty-space menu resets it after Home
    _, places_sub = open_visibility_places_submenu(win, None)
    trash_chk = wait_for("Trash check item", lambda: find(places_sub, "Trash", Atspi.Role.CHECK_MENU_ITEM))
    assert Atspi.Action.do_action(trash_chk, 0)
    wait_for("Trash restored to default slot", lambda: places_rows(win) == ["Computer", "Downloads", home_name, "Trash", "Projects"])

    # 6. Restore deleted Desktop via Send To -> Side Pane (Add Bookmark) without duplicates;
    #    resets to its default slot between Home and Trash
    desk_file = wait_for("Desktop in view", lambda: find_view_cell(win, "Desktop"))
    assert find_sidebar_cell(win, "Desktop") is None
    x, y = cell_point(win, desk_file, 0.5)
    file_menu = right_click_point(win, x, y)
    sendto = wait_for("Send To", lambda: find(file_menu, "Send To", Atspi.Role.MENU))
    sidepane_item = wait_for("Side Pane item", lambda: find(sendto, "Side Pane (Add Bookmark)", Atspi.Role.MENU_ITEM))
    assert Atspi.Action.do_action(sidepane_item, 0)
    wait_for("Desktop restored to default slot", lambda: places_rows(win) == ["Computer", "Downloads", home_name, "Desktop", "Trash", "Projects"])
    assert places_rows(win).count("Desktop") == 1, places_rows(win)

    # 7. Rename a default place ("Computer" -> "my pc")
    click_menu_item(right_click_cell(win, "Computer"), "Rename Shortcut")
    time.sleep(0.12)
    for k in ("KEY_M", "KEY_Y", "KEY_SPACE", "KEY_P", "KEY_C", "KEY_ENTER"):
        press(k)
        time.sleep(0.02)
    wait_for("Computer renamed", lambda: "my pc" in places_rows(win))
    assert xfconf_list("/places-custom-names") == ["computer:/// my pc"], xfconf_list("/places-custom-names")
    expected_before_restart = places_rows(win)

    # 8. Persistence across full restart
    quit_proc(proc)
    time.sleep(0.25)
    proc, win = launch_thunar(thunar_bin, desktop, home)
    assert places_rows(win) == expected_before_restart, (places_rows(win), expected_before_restart)

    # 9. Live cross-process sync with thunar --kanso-chooser
    chooser_proc = launch(thunar_bin, "--kanso-chooser", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    chooser_win = wait_for("kanso-chooser window", lambda: find_thunar_window(desktop, "Save As"))
    wait_for("chooser places match", lambda: places_rows(chooser_win) == expected_before_restart)

    main_view = wait_for("main view", lambda: views().get(win.get_name()))
    wayfire("window-rules/focus-view", id=main_view["id"])
    time.sleep(0.15)

    click_menu_item(right_click_cell(win, "Trash"), "Remove Shortcut")
    wait_for("Trash hidden in chooser live", lambda: "Trash" not in places_rows(chooser_win))

    drag_sidebar_row(win, "Desktop", "my pc", 0.2)
    wait_for("Desktop at top in Thunar", lambda: places_rows(win)[0] == "Desktop")
    wait_for("Desktop at top in chooser live", lambda: places_rows(chooser_win)[0] == "Desktop")

    click_menu_item(right_click_cell(win, "my pc"), "Rename Shortcut")
    time.sleep(0.12)
    press("KEY_BACKSPACE")
    press("KEY_ENTER")
    wait_for("Computer name reset in Thunar", lambda: "Computer" in places_rows(win))
    wait_for("Computer name reset in chooser live", lambda: "Computer" in places_rows(chooser_win))
    assert xfconf_list("/places-custom-names") == [], xfconf_list("/places-custom-names")
    quit_proc(chooser_proc)

    # 10. External gtk-3.0/bookmarks edit preserves custom interleaved order
    time.sleep(2.2)
    before_ext = places_rows(win)
    bookmarks.write_text(
        bookmarks.read_text(encoding="utf-8") + f"{(home / 'Music').as_uri()}\n",
        encoding="utf-8",
    )
    wait_for("Music appended", lambda: places_rows(win) == before_ext + ["Music"])

    # 11. Remove ALL Places items (Places header hides) and recover via Devices header context menu
    for item_name in list(places_rows(win)):
        click_menu_item(right_click_cell(win, item_name), "Remove Shortcut")
        wait_for(f"{item_name} removed", lambda n=item_name: n not in places_rows(win))
    wait_for("Places header hidden", lambda: "Places" not in sidebar_rows(win))

    # Restore Trash first, then Computer: Computer must reset ABOVE Trash (canonical order)
    _, places_sub = open_visibility_places_submenu(win, "Devices")
    trash_chk = wait_for("Trash check in Devices menu", lambda: find(places_sub, "Trash", Atspi.Role.CHECK_MENU_ITEM))
    assert Atspi.Action.do_action(trash_chk, 0)
    wait_for("Places header & Trash restored", lambda: places_rows(win) == ["Trash"])

    # 12. Dropping below last Places item when Recent, Devices, and Network are all hidden
    _, places_sub = open_visibility_places_submenu(win, "Places")
    comp_chk = wait_for("Computer check", lambda: find(places_sub, "Computer", Atspi.Role.CHECK_MENU_ITEM))
    assert Atspi.Action.do_action(comp_chk, 0)
    wait_for("Computer reset above Trash", lambda: places_rows(win) == ["Computer", "Trash"])
    order_two = places_rows(win)

    for section in ("Recent", "Devices", "Network"):
        while section in sidebar_rows(win):
            menu = right_click_cell(win, section)
            sec_sub = wait_for(f"{section} submenu", lambda s=section: find(menu, s, Atspi.Role.MENU))
            checked = [
                c for c in find_all(sec_sub, Atspi.Role.CHECK_MENU_ITEM)
                if c.get_state_set().contains(Atspi.StateType.CHECKED)
            ]
            if checked:
                target_item = checked[0]
                target_name = target_item.get_name()
                assert Atspi.Action.do_action(target_item, 0)
                wait_for(f"{target_name} hidden", lambda n=target_name: n not in sidebar_rows(win))
                continue
            clear_item = find(sec_sub, "Clear Recent", Atspi.Role.MENU_ITEM)
            if clear_item is not None:
                assert Atspi.Action.do_action(clear_item, 0)
                wait_for("Recent cleared and hidden", lambda: "Recent" not in sidebar_rows(win))
                continue
            press("KEY_ESC")
            break
    assert sidebar_rows(win) == ["Places", *order_two], sidebar_rows(win)

    drag_sidebar_row(win, order_two[0], order_two[1], 0.85)
    wait_for("swapped with no Recent/Devices/Network", lambda: places_rows(win) == [order_two[1], order_two[0]])

    quit_proc(proc)
    print("PASS: Thunar unified Places reordering, external top drop, deletion, restoration, renaming, restart persistence, and live chooser sync.")


if __name__ == "__main__":
    try:
        main()
    finally:
        for proc in list(children):
            if proc.poll() is None:
                proc.terminate()
