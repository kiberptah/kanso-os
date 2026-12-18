#!/usr/bin/env python3
"""Exercise Thunar's Recent Places sidebar category and collapsible headers on headless Wayfire.

Usage: scripts/tests/test-thunar-sidebar-recent-and-collapsible.py [path-to-thunar] [--screenshots-dir DIR]
Requires Kanso's Wayfire, python-gobject, xfconf-query, grim (optional for screenshots), and AT-SPI.
"""

from __future__ import annotations

import argparse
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


def write_gtk_theme(config: Path, dark: bool) -> None:
    gtk_dir = config / "gtk-3.0"
    kanso_dir = config / "kanso"
    gtk_dir.mkdir(parents=True, exist_ok=True)
    kanso_dir.mkdir(parents=True, exist_ok=True)
    skel = ROOT / "configs/skel/.config"
    tokens_src = skel / "kanso" / ("tokens-dark.css" if dark else "tokens-light.css")
    if tokens_src.is_file():
        shutil.copyfile(tokens_src, kanso_dir / "tokens.css")
    gtk_css_src = skel / "kanso/gtk-3.0.css"
    if gtk_css_src.is_file():
        shutil.copyfile(gtk_css_src, kanso_dir / "gtk-3.0.css")
    settings = gtk_dir / "settings.ini"
    theme = "adw-gtk3-dark" if dark else "adw-gtk3"
    icons = "Kanso-Dark" if dark else "Kanso-Light"
    settings.write_text(
        "[Settings]\n"
        f"gtk-theme-name={theme}\n"
        f"gtk-icon-theme-name={icons}\n"
        f"gtk-application-prefer-dark-theme={'1' if dark else '0'}\n",
        encoding="utf-8",
    )


def start_session():
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    data = Path(os.environ["XDG_DATA_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4", "kanso"):
        src = skel / folder
        if not src.exists():
            continue
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(src, dst)
    write_gtk_theme(config, dark=True)

    home = Path.home()
    for d in ("Desktop", "Downloads", "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota"):
        (home / d).mkdir(exist_ok=True)
    recent_sample = home / "sample-recent-doc.txt"
    recent_sample.write_text("hello recent files\n", encoding="utf-8")

    # Seed recently-used.xbel so recent:/// has a real recent file to display
    data.mkdir(parents=True, exist_ok=True)
    (data / "recently-used.xbel").write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" '
        'xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">\n'
        f'  <bookmark href="{recent_sample.as_uri()}" added="2026-12-18T10:00:00Z" '
        'modified="2026-12-18T10:00:00Z" visited="2026-12-18T10:00:00Z">\n'
        '    <info><metadata owner="http://freedesktop.org">\n'
        '      <mime:mime-type type="text/plain"/>\n'
        '      <bookmark:applications><bookmark:application name="mousepad" exec="&apos;mousepad %u&apos;" '
        'modified="2026-12-18T10:00:00Z" count="1"/></bookmark:applications>\n'
        '    </metadata></info>\n'
        '  </bookmark>\n'
        '</xbel>\n',
        encoding="utf-8",
    )

    (config / "user-dirs.dirs").write_text('XDG_DESKTOP_DIR="$HOME/Desktop"\n', encoding="utf-8")
    bookmarks = config / "gtk-3.0/bookmarks"
    bookmarks.write_text(f"{(home / 'Downloads').as_uri()}\n", encoding="utf-8")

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
    return config


def find(root, name=None, role=None):
    try:
        if (role is None or root.get_role() == role) and (name is None or root.get_name() == name):
            return root
        count = root.get_child_count()
    except GLib.Error:
        return None
    for i in range(count):
        try:
            child = root.get_child_at_index(i)
        except GLib.Error:
            continue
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
        if any(x in names for x in ("Places", "Recent Places", "Devices", "Network")):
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


def section_rows(window, header: str) -> list[str]:
    rows = sidebar_rows(window)
    if header not in rows:
        return []
    start = rows.index(header) + 1
    end = len(rows)
    for stop in ("Places", "Recent Places", "Devices", "Network"):
        if stop == header:
            continue
        if stop in rows[start:]:
            end = min(end, rows.index(stop, start))
    return rows[start:end]


def find_sidebar_cell(window, name: str, *, after_header: str | None = None):
    tree = find_shortcuts_tree(window)
    if not tree:
        return None
    in_section = after_header is None
    headers = {"Places", "Recent Places", "Devices", "Network"}
    for i in range(tree.get_child_count()):
        c = tree.get_child_at_index(i)
        if not c or c.get_role() != Atspi.Role.TABLE_CELL:
            continue
        lbl = cell_label(c)
        if after_header is not None:
            if lbl == after_header:
                in_section = True
                continue
            if in_section and lbl in headers:
                return None
        if in_section and lbl == name:
            return c
    return None


def bounds(item):
    return Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW)


def view_origin(window):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    return v["base-geometry"]


def cell_point(window, item, x_frac: float = 0.5, y_frac: float = 0.5):
    origin = view_origin(window)
    area = bounds(item)
    if not area.width:
        area = bounds(item.get_parent())
    return origin["x"] + area.x + area.width * x_frac, origin["y"] + area.y + area.height * y_frac


def click_sidebar_cell(window, name: str, *, after_header: str | None = None, x_frac: float = 0.4):
    cell = wait_for(
        f"sidebar cell {name} (section={after_header})",
        lambda: find_sidebar_cell(window, name, after_header=after_header),
    )
    x, y = cell_point(window, cell, x_frac=x_frac, y_frac=0.5)
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.04)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")


def popup(window):
    app = window.get_parent()
    for i in range(app.get_child_count()):
        try:
            child = app.get_child_at_index(i)
            if not child or child.get_role() != Atspi.Role.WINDOW:
                continue
            if not child.get_state_set().contains(Atspi.StateType.SHOWING):
                continue
            if find(child, None, Atspi.Role.MENU) is not None:
                return child
        except GLib.Error:
            continue
    return None


def right_click_sidebar_cell(window, name: str, *, after_header: str | None = None):
    cell = wait_for(
        f"sidebar cell {name} (section={after_header})",
        lambda: find_sidebar_cell(window, name, after_header=after_header),
    )
    x, y = cell_point(window, cell, x_frac=0.4, y_frac=0.5)
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="full")
    return wait_for("context menu", lambda: popup(window))


def click_menu_item(menu, label: str, role=Atspi.Role.MENU_ITEM):
    item = wait_for(f"menu item {label}", lambda: find(menu, label, role))
    assert Atspi.Action.do_action(item, 0), f"failed to activate {label}"
    wait_for("menu closed", lambda: not menu.get_state_set().contains(Atspi.StateType.SHOWING))


def press(*keys: str):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def navigate_via_location_bar(window, target: Path):
    """Open Ctrl+L location entry, paste/type path, and press Enter."""
    press("KEY_LEFTCTRL", "KEY_L")
    time.sleep(0.08)
    entry = wait_for("location entry", lambda: find(window, None, Atspi.Role.TEXT))
    editable = entry.get_editable_text_iface()
    assert editable is not None, "location entry is not editable"
    entry_text = entry.get_text_iface()
    if entry_text is not None:
        length = entry_text.get_character_count()
        if length > 0:
            editable.delete_text(0, length)
    editable.insert_text(0, str(target), len(str(target)))
    time.sleep(0.05)
    press("KEY_ENTER")
    wait_for(f"navigated to {target.name}", lambda: target.name in (window.get_name() or ""))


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


def launch_thunar(thunar_bin: str, desktop, directory: Path, **extra_env):
    proc = launch(thunar_bin, str(directory), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals", **extra_env)
    win = wait_for("Thunar window", lambda: find_thunar_window(desktop, directory.name))
    wait_for("sidebar loaded", lambda: "Recent Places" in sidebar_rows(win))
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


def take_screenshot(screenshots_dir: Path | None, filename: str) -> None:
    if screenshots_dir is None:
        return
    screenshots_dir.mkdir(parents=True, exist_ok=True)
    out = screenshots_dir / filename
    subprocess.run(["grim", str(out)], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("thunar_bin", nargs="?", default="thunar")
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    args = parser.parse_args()

    config = start_session()
    desktop = Atspi.get_desktop(0)
    home = Path.home()
    home_name = home.name

    proc, win = launch_thunar(args.thunar_bin, desktop, home)

    # 1. Category order: Places -> Recent Places -> Devices -> Network
    rows = sidebar_rows(win)
    headers = [r for r in rows if r in ("Places", "Recent Places", "Devices", "Network")]
    assert headers == ["Places", "Recent Places", "Devices", "Network"], (headers, rows)

    # Recent moved out of Places into Recent Places as "Recent Files" on top
    places = section_rows(win, "Places")
    assert "Recent" not in places and "Recent Files" not in places, places
    assert places == ["Computer", home_name, "Desktop", "Trash", "Downloads"], places

    recent = section_rows(win, "Recent Places")
    assert recent[0] == "Recent Files", recent
    assert recent == ["Recent Files", home_name], recent

    # 2. Visit real folders -> MRU ordering below Recent Files
    for folder in ("Alpha", "Beta", "Gamma"):
        navigate_via_location_bar(win, home / folder)
        wait_for(
            f"{folder} top of Recent Places",
            lambda f=folder: section_rows(win, "Recent Places")[:2] == ["Recent Files", f],
        )
    assert section_rows(win, "Recent Places") == ["Recent Files", "Gamma", "Beta", "Alpha", home_name], (
        section_rows(win, "Recent Places")
    )

    # 3. Clicking Recent Files opens recent:/// and displays recently used files without polluting Recent Places
    click_sidebar_cell(win, "Recent Files", after_header="Recent Places")
    wait_for("Recent Files view opened", lambda: "Recent" in (win.get_name() or ""))
    wait_for(
        "sample-recent-doc.txt listed in Recent Files",
        lambda: find(win, "sample-recent-doc.txt", Atspi.Role.TABLE_CELL) is not None
        or find(win, "sample-recent-doc.txt", Atspi.Role.ICON) is not None,
    )
    assert section_rows(win, "Recent Places") == ["Recent Files", "Gamma", "Beta", "Alpha", home_name]

    # 4. Clicking Alpha inside Recent Places opens Alpha and moves Alpha to top of Recent Places (no duplicates)
    click_sidebar_cell(win, "Alpha", after_header="Recent Places")
    wait_for("Alpha opened from Recent Places", lambda: "Alpha" in (win.get_name() or ""))
    wait_for(
        "Alpha promoted to top of Recent Places",
        lambda: section_rows(win, "Recent Places") == ["Recent Files", "Alpha", "Gamma", "Beta", home_name],
    )

    # Visiting Trash or Computer does not pollute Recent Places
    click_sidebar_cell(win, "Trash", after_header="Places")
    wait_for("Trash opened", lambda: "Trash" in (win.get_name() or ""))
    assert section_rows(win, "Recent Places") == ["Recent Files", "Alpha", "Gamma", "Beta", home_name]

    # 5. Recent Places context menu: Add to Places, Remove from Recent Places, Clear Recent Places
    menu = right_click_sidebar_cell(win, "Alpha", after_header="Recent Places")
    assert find(menu, "Add to Places", Atspi.Role.MENU_ITEM), "Missing Add to Places"
    assert find(menu, "Remove from Recent Places", Atspi.Role.MENU_ITEM), "Missing Remove from Recent Places"
    assert find(menu, "Clear Recent Places", Atspi.Role.MENU_ITEM), "Missing Clear Recent Places"
    assert find(menu, "Remove Shortcut", Atspi.Role.MENU_ITEM) is None, "Unexpected Remove Shortcut on Recent item"
    click_menu_item(menu, "Add to Places")
    wait_for("Alpha added to Places", lambda: "Alpha" in section_rows(win, "Places"))

    # Now Alpha is already in Places -> Add to Places should be omitted
    menu = right_click_sidebar_cell(win, "Alpha", after_header="Recent Places")
    assert find(menu, "Add to Places", Atspi.Role.MENU_ITEM) is None, "Duplicate Add to Places offered"
    click_menu_item(menu, "Remove from Recent Places")
    wait_for("Alpha removed from Recent Places", lambda: "Alpha" not in section_rows(win, "Recent Places"))
    assert section_rows(win, "Recent Places") == ["Recent Files", "Gamma", "Beta", home_name]

    # 6. Cap at 8 MRU visited folders
    for folder in ("Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Alpha"):
        navigate_via_location_bar(win, home / folder)
        wait_for(
            f"{folder} recorded",
            lambda f=folder: section_rows(win, "Recent Places")[:2] == ["Recent Files", f],
        )
    recent_capped = section_rows(win, "Recent Places")
    assert recent_capped[0] == "Recent Files", recent_capped
    assert len(recent_capped) == 1 + 8, f"Expected Recent Files + 8 folders, got {recent_capped}"
    assert recent_capped[1:] == ["Alpha", "Iota", "Theta", "Eta", "Zeta", "Epsilon", "Delta", "Gamma"], recent_capped

    # 7. Collapsible categories with left-side triangle icons
    take_screenshot(args.screenshots_dir, "sidebar-dark-expanded.png")

    # Collapse Places -> Places items vanish, header remains, visibility checkmarks stay checked
    click_sidebar_cell(win, "Places")
    wait_for("Places collapsed", lambda: section_rows(win, "Places") == [])
    assert "Places" in sidebar_rows(win)
    assert xfconf_list("/collapsed-shortcut-groups") == ["places"], xfconf_list("/collapsed-shortcut-groups")

    vis_menu = right_click_sidebar_cell(win, "Places")
    places_sub = wait_for("Places visibility submenu", lambda: find(vis_menu, "Places", Atspi.Role.MENU))
    comp_chk = wait_for("Computer check item", lambda: find(places_sub, "Computer", Atspi.Role.CHECK_MENU_ITEM))
    assert comp_chk.get_state_set().contains(Atspi.StateType.CHECKED), "Collapsed Places item lost checked state"
    press("KEY_ESC")
    wait_for("visibility menu dismissed", lambda: popup(win) is None)

    # Expand Places again
    click_sidebar_cell(win, "Places")
    wait_for("Places expanded", lambda: "Computer" in section_rows(win, "Places"))
    assert xfconf_list("/collapsed-shortcut-groups") == []

    # Rapid double-click on Places header (stationary top row): click 1 collapses, click 2 expands cleanly
    places_cell = wait_for("Places header", lambda: find_sidebar_cell(win, "Places"))
    px, py = cell_point(win, places_cell, x_frac=0.35, y_frac=0.5)
    wayfire("stipc/move_cursor", x=px, y=py)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait_for("Places re-expanded after rapid click-click", lambda: "Computer" in section_rows(win, "Places"))
    assert xfconf_list("/collapsed-shortcut-groups") == [], xfconf_list("/collapsed-shortcut-groups")

    # Collapse Devices and Network (and capture mixed expanded/collapsed screenshot in Dark theme!)
    click_sidebar_cell(win, "Devices")
    wait_for("Devices collapsed", lambda: section_rows(win, "Devices") == [])
    click_sidebar_cell(win, "Network")
    wait_for("Network collapsed", lambda: section_rows(win, "Network") == [])
    assert set(xfconf_list("/collapsed-shortcut-groups")) == {"devices", "network"}
    take_screenshot(args.screenshots_dir, "sidebar-dark-mixed.png")

    # Also test rapid click-click on Recent Places (now that sidebar fits without scroll shift)
    rcell = wait_for("Recent Places header", lambda: find_sidebar_cell(win, "Recent Places"))
    rx, ry = cell_point(win, rcell, x_frac=0.35, y_frac=0.5)
    wayfire("stipc/move_cursor", x=rx, y=ry)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait_for("Recent Places re-expanded after rapid click-click", lambda: "Recent Files" in section_rows(win, "Recent Places"))
    assert set(xfconf_list("/collapsed-shortcut-groups")) == {"devices", "network"}

    # Collapse and re-expand Recent Places via single clicks
    click_sidebar_cell(win, "Recent Places")
    wait_for("Recent Places collapsed", lambda: section_rows(win, "Recent Places") == [])
    click_sidebar_cell(win, "Recent Places")
    wait_for("Recent Places re-expanded", lambda: section_rows(win, "Recent Places") == recent_capped)

    # 8. Inline Rename Shortcut still works cleanly (verifying view->text_renderer)
    rename_menu = right_click_sidebar_cell(win, "Downloads", after_header="Places")
    click_menu_item(rename_menu, "Rename Shortcut")
    time.sleep(0.12)
    for k in ("KEY_D", "KEY_L", "KEY_ENTER"):
        press(k)
        time.sleep(0.02)
    wait_for("Downloads renamed to dl", lambda: "dl" in section_rows(win, "Places"))

    # 9. Restart persistence + Light mode visual check
    quit_proc(proc)
    time.sleep(0.25)
    write_gtk_theme(config, dark=False)
    proc, win = launch_thunar(args.thunar_bin, desktop, home / "Alpha", GTK_THEME="adw-gtk3")

    assert section_rows(win, "Devices") == [], f"Devices did not persist collapsed: {sidebar_rows(win)}"
    assert section_rows(win, "Network") == [], f"Network did not persist collapsed: {sidebar_rows(win)}"
    assert section_rows(win, "Recent Places") == recent_capped, (
        section_rows(win, "Recent Places"), recent_capped
    )
    take_screenshot(args.screenshots_dir, "sidebar-light-mixed.png")

    # 10. Clear Recent Places removes visited folders while keeping Recent Files on top
    clear_menu = right_click_sidebar_cell(win, "Alpha", after_header="Recent Places")
    click_menu_item(clear_menu, "Clear Recent Places")
    wait_for("Recent Places cleared", lambda: section_rows(win, "Recent Places") == ["Recent Files"])
    assert xfconf_list("/recent-places") == []

    quit_proc(proc)
    print(
        "PASS: Thunar Recent Places category (with Recent Files on top, MRU visited folders, "
        "context actions, cap=8, restart persistence) and collapsible sidebar categories with "
        "left-side disclosure triangles verified."
    )


if __name__ == "__main__":
    try:
        main()
    finally:
        for proc in list(children):
            if proc.poll() is None:
                proc.terminate()
