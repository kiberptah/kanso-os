#!/usr/bin/env python3
"""End-to-end headless Wayfire test for Thunar's unified reorderable list dialogs.

Tests all three dialogs backed by KansoReorderList:
  1. Configure Columns in the Detailed List View (ThunarColumnEditor)
  2. Configure the Toolbar (ThunarToolbarEditor)
  3. Custom Actions (ThunarUcaChooser)

Usage:
  scripts/tests/test-thunar-reorderable-list-dialogs.py [path-to-thunar] [--screenshots DIR] [--skip-uca]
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
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "180", sys.executable, *sys.argv,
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
    process = subprocess.Popen(
        argv,
        env={**os.environ, **env},
        cwd=Path.home(),
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=log,
    )
    children.append(process)
    return process


def stop_proc(proc: subprocess.Popen | None):
    if proc is None:
        return
    if proc in children:
        children.remove(proc)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def wait_for(what: str, condition, timeout_s: float = 10.0):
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


def install_theme_mode(config: Path, mode: str) -> None:
    kanso_src = ROOT / "configs/skel/.config/kanso"
    kanso_dst = config / "kanso"
    if kanso_dst.exists():
        shutil.rmtree(kanso_dst)
    shutil.copytree(kanso_src, kanso_dst)
    tokens_file = "tokens-dark.css" if mode == "dark" else "tokens-light.css"
    (kanso_dst / "tokens.css").write_text(f'@import url("{tokens_file}");\n', encoding="utf-8")

    gtk_dir = config / "gtk-3.0"
    gtk_dir.mkdir(parents=True, exist_ok=True)
    prefer_dark = "1" if mode == "dark" else "0"
    theme_name = "adw-gtk3-dark" if mode == "dark" else "adw-gtk3"
    icon_theme = "Kanso-Dark" if mode == "dark" else "Kanso-Light"
    (gtk_dir / "settings.ini").write_text(
        "[Settings]\n"
        f"gtk-theme-name={theme_name}\n"
        f"gtk-application-prefer-dark-theme={prefer_dark}\n"
        f"gtk-icon-theme-name={icon_theme}\n"
        "gtk-font-name=Google Sans 10\n",
        encoding="utf-8",
    )
    (gtk_dir / "gtk.css").write_text(
        '@import url("../kanso/tokens.css");\n'
        '@import url("../kanso/gtk-3.0.css");\n',
        encoding="utf-8",
    )


def seed_uca_xml(config: Path) -> Path:
    thunar_cfg = config / "Thunar"
    thunar_cfg.mkdir(parents=True, exist_ok=True)
    uca_path = thunar_cfg / "uca.xml"
    uca_path.write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        "<actions>\n"
        "  <action>\n"
        "    <icon>utilities-terminal</icon>\n"
        "    <name>Alpha Action</name>\n"
        "    <submenu></submenu>\n"
        "    <unique-id>1000-1</unique-id>\n"
        "    <command>echo alpha %f</command>\n"
        "    <description>First custom action</description>\n"
        "    <range>*</range>\n"
        "    <patterns>*</patterns>\n"
        "    <directories/>\n"
        "  </action>\n"
        "  <action>\n"
        "    <icon>document-edit</icon>\n"
        "    <name>Beta Action</name>\n"
        "    <submenu></submenu>\n"
        "    <unique-id>1000-2</unique-id>\n"
        "    <command>echo beta %f</command>\n"
        "    <description>Second custom action</description>\n"
        "    <range>*</range>\n"
        "    <patterns>*</patterns>\n"
        "    <text-files/>\n"
        "  </action>\n"
        "  <action>\n"
        "    <icon>folder-open</icon>\n"
        "    <name>Gamma Action</name>\n"
        "    <submenu></submenu>\n"
        "    <unique-id>1000-3</unique-id>\n"
        "    <command>echo gamma %f</command>\n"
        "    <description>Third custom action</description>\n"
        "    <range>*</range>\n"
        "    <patterns>*</patterns>\n"
        "    <other-files/>\n"
        "  </action>\n"
        "  <action>\n"
        "    <icon>system-search</icon>\n"
        "    <name>Delta Action</name>\n"
        "    <submenu></submenu>\n"
        "    <unique-id>1000-4</unique-id>\n"
        "    <command>echo delta %f</command>\n"
        "    <description>Fourth custom action</description>\n"
        "    <range>*</range>\n"
        "    <patterns>*</patterns>\n"
        "    <directories/>\n"
        "  </action>\n"
        "</actions>\n",
        encoding="utf-8",
    )
    return uca_path


def read_uca_names(uca_path: Path) -> list[str]:
    tree = ET.parse(uca_path)
    return [el.text or "" for el in tree.getroot().findall("./action/name")]


def start_session():
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(skel / folder, dst)
    install_theme_mode(config, "dark")

    home = Path.home()
    (home / "Desktop").mkdir(exist_ok=True)
    (config / "user-dirs.dirs").write_text('XDG_DESKTOP_DIR="$HOME/Desktop"\n', encoding="utf-8")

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

    wait_for("AT-SPI registry", lambda: bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "NameHasOwner", V("(s)", ("org.a11y.atspi.Registry",)), None, Gio.DBusCallFlags.NONE, 1500)[0])
    Atspi.init()
    return config, Atspi.get_desktop(0)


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


def find_thunar_app(desktop):
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and "thunar" in (app.get_name() or "").lower():
            return app
    return None


def find_thunar_window(desktop, title_substr: str, roles=(Atspi.Role.FRAME, Atspi.Role.DIALOG)):
    app = find_thunar_app(desktop)
    if app is None:
        return None
    for j in range(app.get_child_count()):
        win = app.get_child_at_index(j)
        if win and win.get_role() in roles and title_substr in (win.get_name() or ""):
            return win
    return None


def view_origin(window):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    return v["id"], v["base-geometry"]


def focus_window(window):
    vid, _ = view_origin(window)
    wayfire("window-rules/focus-view", id=vid)
    time.sleep(0.12)


def bounds(item):
    return Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW)


def screen_point(window, item, rel_x: float = 0.5, rel_y: float = 0.5):
    _, origin = view_origin(window)
    area = bounds(item)
    if not area.width:
        area = bounds(item.get_parent())
    return origin["x"] + area.x + area.width * rel_x, origin["y"] + area.y + area.height * rel_y


def click_at(x: float, y: float, double: bool = False):
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.05)
    for n in range(2 if double else 1):
        wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
        time.sleep(0.03)
        wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
        if double and n == 0:
            time.sleep(0.06)
    time.sleep(0.12)


def press(*keys: str):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    time.sleep(0.03)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)
    time.sleep(0.10)


def drag_row(sx: float, sy: float, dx: float, dy: float, cancel_with_escape: bool = False):
    wayfire("stipc/move_cursor", x=sx, y=sy)
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
    time.sleep(0.06)
    steps = 16
    for step in range(1, steps + 1):
        t = step / steps
        wayfire("stipc/move_cursor", x=sx + (dx - sx) * t, y=sy + (dy - sy) * t)
        time.sleep(0.025)
    time.sleep(0.10)
    if cancel_with_escape:
        press("KEY_ESC")
        time.sleep(0.08)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
    time.sleep(0.25)


def capture_window_shot(window, out_path: Path):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    geom = v["geometry"]
    full = RUNTIME / f"full-{out_path.name}"
    subprocess.run(["grim", str(full)], check=True)
    # Crop to the visible dialog window geometry (excluding CSD shadow margin)
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    pb = GdkPixbuf.Pixbuf.new_from_file(str(full))
    x = max(0, int(geom["x"]))
    y = max(0, int(geom["y"]))
    w = min(pb.get_width() - x, int(geom["width"]))
    h = min(pb.get_height() - y, int(geom["height"]))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    if w > 40 and h > 40:
        sub = pb.new_subpixbuf(x, y, w, h)
        sub.savev(str(out_path), "png", [], [])
    else:
        shutil.copy2(full, out_path)


def get_listbox_rows(dialog):
    lb = wait_for("GtkListBox", lambda: find(dialog, role=Atspi.Role.LIST_BOX))
    rows = []
    for i in range(lb.get_child_count()):
        child = lb.get_child_at_index(i)
        if child and child.get_role() == Atspi.Role.LIST_ITEM:
            rows.append(child)
    return lb, rows


def row_label_text(row) -> str:
    labels = find_all(row, Atspi.Role.LABEL)
    return " ".join((lbl.get_name() or "").strip() for lbl in labels if (lbl.get_name() or "").strip())


def row_checkbox(row):
    return find(row, role=Atspi.Role.CHECK_BOX)


def get_row_labels(dialog) -> list[str]:
    _, rows = get_listbox_rows(dialog)
    return [row_label_text(r) for r in rows]


def get_details_column_headers(main_win) -> list[str]:
    for tree in find_all(main_win, Atspi.Role.TREE_TABLE) + find_all(main_win, Atspi.Role.TABLE):
        headers = find_all(tree, Atspi.Role.TABLE_COLUMN_HEADER)
        if any((h.get_name() or "") == "Name" for h in headers):
            visible = [
                (bounds(h).x, h.get_name() or "")
                for h in headers
                if bounds(h).width > 0 and (h.get_name() or "")
            ]
            visible.sort(key=lambda pair: pair[0])
            return [name for _, name in visible]
    return []


def click_widget(window, widget, double: bool = False):
    x, y = screen_point(window, widget, rel_x=0.5, rel_y=0.5)
    click_at(x, y, double=double)


def open_menu_item(main_win, menu_name: str, item_substr: str):
    focus_window(main_win)
    menu = wait_for(f"menu {menu_name}", lambda: find(main_win, menu_name, Atspi.Role.MENU))
    before_ids = {v["id"] for v in wayfire("window-rules/list-views") if v["mapped"]}
    click_widget(main_win, menu)
    popup = wait_for(
        f"popup menu for {menu_name}",
        lambda: next(
            (v for v in wayfire("window-rules/list-views") if v["mapped"] and v["id"] not in before_ids),
            None,
        ),
    )
    item = wait_for(
        f"menu item {item_substr}",
        lambda: next(
            (m for m in find_all(menu, Atspi.Role.MENU_ITEM) if item_substr.lower() in (m.get_name() or "").lower()),
            None,
        ),
    )
    for _ in range(35):
        press("KEY_DOWN")
        if item.get_state_set().contains(Atspi.StateType.SELECTED):
            press("KEY_ENTER")
            time.sleep(0.25)
            return
    raise RuntimeError(f"Could not select menu item {item_substr!r} in {menu_name!r}")


def test_column_editor(desktop, main_win, screenshot_dir: Path | None) -> None:
    print("Testing Configure Columns dialog...")
    open_menu_item(main_win, "View", "Configure Columns")
    dlg = wait_for(
        "Configure Columns dialog",
        lambda: find_thunar_window(desktop, "Configure Columns in the Detailed List View"),
    )
    focus_window(dlg)
    _, geom = view_origin(dlg)
    assert geom["width"] >= 440, f"Expected resizable non-cramped Columns dialog, got width={geom['width']}"

    if screenshot_dir is not None:
        capture_window_shot(dlg, screenshot_dir / "thunar-column-editor-dark.png")

    initial_labels = get_row_labels(dlg)
    assert initial_labels[:5] == ["Name", "Size", "Size in Bytes", "Type", "Date Modified"], initial_labels[:6]
    print(f"  [ok] Initial columns order: {initial_labels[:5]}")

    # 1. Drag "Date Modified" (index 4) upward onto "Size" (index 1)
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[4], rel_x=0.6, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[1], rel_x=0.6, rel_y=0.35)
    drag_row(sx, sy, dx, dy)

    def check_col_order(idx: int, name: str):
        lbls = get_row_labels(dlg)
        return lbls if len(lbls) > idx and lbls[idx] == name else None

    after_drag = wait_for("Date Modified reordered to index 1", lambda: check_col_order(1, "Date Modified"))
    assert after_drag[:5] == ["Name", "Date Modified", "Size", "Size in Bytes", "Type"], after_drag[:6]

    # Verify live Details view column header sync
    def check_live_headers():
        h = get_details_column_headers(main_win)
        return h if len(h) >= 4 and h[1] == "Date Modified" else None

    live_headers = wait_for("Details view headers synced live", check_live_headers)
    assert live_headers[:4] == ["Name", "Date Modified", "Size", "Type"], live_headers
    print(f"  [ok] Drag-to-reorder synced dialog & live Details headers: {live_headers[:4]}")

    # 2. Drag "Type" (index 4) up to index 0, then cancel with Escape -> must keep dialog open & revert order
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[4], rel_x=0.6, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[0], rel_x=0.6, rel_y=0.3)
    drag_row(sx, sy, dx, dy, cancel_with_escape=True)
    assert find_thunar_window(desktop, "Configure Columns in the Detailed List View") is not None, "Escape closed dialog instead of cancelling drag"
    after_cancel = get_row_labels(dlg)
    assert after_cancel[:5] == after_drag[:5], (after_cancel[:5], after_drag[:5])
    reverted_headers = wait_for("Details view headers reverted after Escape cancel", check_live_headers)
    assert reverted_headers[:4] == ["Name", "Date Modified", "Size", "Type"], reverted_headers
    print("  [ok] Escape mid-drag cancelled cleanly and reverted order + live Details headers")

    # 3. Animated Move Down button on selected row ("Type" at index 4? Wait: click Date Modified at index 1 first)
    _, rows = get_listbox_rows(dlg)
    cx, cy = screen_point(dlg, rows[1], rel_x=0.5, rel_y=0.5)
    click_at(cx, cy)
    down_btn = wait_for("Move Down button", lambda: find(dlg, "Move Down", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, down_btn)
    after_down = wait_for("Move Down moved Date Modified to index 2", lambda: check_col_order(2, "Date Modified"))
    assert after_down[:5] == ["Name", "Size", "Date Modified", "Size in Bytes", "Type"], after_down[:6]
    print("  [ok] Move Down button reordered row cleanly")

    # 4. Keyboard Alt+Up moves selected row back to index 1
    _, rows = get_listbox_rows(dlg)
    cx, cy = screen_point(dlg, rows[2], rel_x=0.5, rel_y=0.5)
    click_at(cx, cy)
    press("KEY_LEFTALT", "KEY_UP")
    after_alt_up = wait_for("Alt+Up moved Date Modified back to index 1", lambda: check_col_order(1, "Date Modified"))
    assert after_alt_up[:5] == ["Name", "Date Modified", "Size", "Size in Bytes", "Type"], after_alt_up[:6]
    print("  [ok] Alt+Up keyboard reorder worked")

    # 5. Double-click toggles mutable column visibility ("Size in Bytes" at index 3 -> becomes visible)
    time.sleep(0.35)
    _, rows = get_listbox_rows(dlg)
    cb_before = row_checkbox(rows[3]).get_state_set().contains(Atspi.StateType.CHECKED)
    assert not cb_before
    cx, cy = screen_point(dlg, rows[3], rel_x=0.5, rel_y=0.5)
    click_at(cx, cy, double=True)
    wait_for(
        "Size in Bytes checked after double-click",
        lambda: row_checkbox(get_listbox_rows(dlg)[1][3]).get_state_set().contains(Atspi.StateType.CHECKED),
    )
    # Hide button hides it again
    hide_btn = wait_for("Hide button", lambda: find(dlg, "Hide", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, hide_btn)
    wait_for(
        "Size in Bytes unchecked after Hide",
        lambda: not row_checkbox(get_listbox_rows(dlg)[1][3]).get_state_set().contains(Atspi.StateType.CHECKED),
    )
    print("  [ok] Double-click and Hide/Show visibility toggle worked")

    # 6. Use Default restores original order
    def_btn = wait_for("Use Default button", lambda: find(dlg, "Use Default", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, def_btn)
    restored = wait_for(
        "Default column order restored",
        lambda: lbls if (lbls := get_row_labels(dlg))[:5] == initial_labels[:5] else None,
    )
    assert restored[:5] == initial_labels[:5]
    print("  [ok] Use Default restored default column order")

    close_btn = wait_for("Close button", lambda: find(dlg, "Close", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, close_btn)
    wait_for(
        "Configure Columns dialog closed",
        lambda: find_thunar_window(desktop, "Configure Columns in the Detailed List View") is None,
    )


def test_toolbar_editor(desktop, main_win, screenshot_dir: Path | None) -> None:
    print("Testing Configure the Toolbar dialog...")
    open_menu_item(main_win, "View", "Configure Toolbar")
    dlg = wait_for("Configure Toolbar dialog", lambda: find_thunar_window(desktop, "Configure the Toolbar"))
    focus_window(dlg)

    if screenshot_dir is not None:
        capture_window_shot(dlg, screenshot_dir / "thunar-toolbar-editor-dark.png")

    initial_labels = get_row_labels(dlg)
    assert len(initial_labels) >= 5, initial_labels
    moved_item = initial_labels[1]
    print(f"  [ok] Initial toolbar rows: {initial_labels[:6]}")

    # Drag index 1 down to index 3
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[1], rel_x=0.6, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[3], rel_x=0.6, rel_y=0.75)
    drag_row(sx, sy, dx, dy)

    after_drag = wait_for(
        f"{moved_item} reordered to index 3",
        lambda: lbls if len(lbls := get_row_labels(dlg)) > 3 and lbls[3] == moved_item else None,
    )
    assert after_drag[3] == moved_item
    print(f"  [ok] Toolbar drag-to-reorder worked: {after_drag[:5]}")

    # Escape mid-drag cancels cleanly
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[3], rel_x=0.6, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[0], rel_x=0.6, rel_y=0.3)
    drag_row(sx, sy, dx, dy, cancel_with_escape=True)
    assert find_thunar_window(desktop, "Configure the Toolbar") is not None
    assert get_row_labels(dlg)[:5] == after_drag[:5]
    print("  [ok] Toolbar Escape cancel preserved order & kept dialog open")

    # Reset to default order and close
    def_btn = wait_for("Default Order button", lambda: find(dlg, "Default Order", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, def_btn)
    time.sleep(0.15)
    close_btn = wait_for("Close button", lambda: find(dlg, "Close", Atspi.Role.PUSH_BUTTON))
    click_widget(dlg, close_btn)
    wait_for("Configure Toolbar dialog closed", lambda: find_thunar_window(desktop, "Configure the Toolbar") is None)


def test_uca_chooser(desktop, main_win, uca_path: Path, screenshot_dir: Path | None) -> None:
    print("Testing Custom Actions dialog...")
    open_menu_item(main_win, "Settings", "Configure custom actions")
    dlg = wait_for("Custom Actions dialog", lambda: find_thunar_window(desktop, "Custom Actions"))
    focus_window(dlg)

    if screenshot_dir is not None:
        capture_window_shot(dlg, screenshot_dir / "thunar-uca-chooser-dark.png")

    initial_labels = get_row_labels(dlg)
    assert len(initial_labels) == 4, initial_labels
    assert all(name in lbl for name, lbl in zip(["Alpha Action", "Beta Action", "Gamma Action", "Delta Action"], initial_labels))
    print(f"  [ok] Initial custom actions: {read_uca_names(uca_path)}")

    # 1. Drag Delta Action (index 3) upward to index 0
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[3], rel_x=0.5, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[0], rel_x=0.5, rel_y=0.25)
    drag_row(sx, sy, dx, dy)

    wait_for(
        "Delta Action moved to index 0 and saved to uca.xml",
        lambda: read_uca_names(uca_path) == ["Delta Action", "Alpha Action", "Beta Action", "Gamma Action"],
    )
    print(f"  [ok] Custom Actions drag-to-reorder persisted to uca.xml: {read_uca_names(uca_path)}")

    # 2. Drag Gamma Action (index 3) up to index 0 and press Escape -> dialog stays open, uca.xml unchanged
    _, rows = get_listbox_rows(dlg)
    sx, sy = screen_point(dlg, rows[3], rel_x=0.5, rel_y=0.5)
    dx, dy = screen_point(dlg, rows[0], rel_x=0.5, rel_y=0.25)
    drag_row(sx, sy, dx, dy, cancel_with_escape=True)
    assert find_thunar_window(desktop, "Custom Actions") is not None, "Escape closed Custom Actions instead of cancelling drag"
    assert read_uca_names(uca_path) == ["Delta Action", "Alpha Action", "Beta Action", "Gamma Action"]
    print("  [ok] Custom Actions Escape cancel kept dialog open and left uca.xml unchanged")

    # 3. Click Delta Action (index 0) and press Alt+Down -> moves to index 1 and saves
    _, rows = get_listbox_rows(dlg)
    cx, cy = screen_point(dlg, rows[0], rel_x=0.5, rel_y=0.5)
    click_at(cx, cy)
    press("KEY_LEFTALT", "KEY_DOWN")
    wait_for(
        "Alt+Down moved Delta Action to index 1",
        lambda: read_uca_names(uca_path) == ["Alpha Action", "Delta Action", "Beta Action", "Gamma Action"],
    )
    print(f"  [ok] Custom Actions Alt+Down persisted: {read_uca_names(uca_path)}")

    # 4. Double-click row 0 opens Edit Action dialog
    time.sleep(0.35)
    _, rows = get_listbox_rows(dlg)
    cx, cy = screen_point(dlg, rows[0], rel_x=0.5, rel_y=0.5)
    click_at(cx, cy, double=True)
    edit_dlg = wait_for("Edit Action dialog", lambda: find_thunar_window(desktop, "Edit Action"))
    focus_window(edit_dlg)
    cancel_btn = wait_for("Cancel button", lambda: find(edit_dlg, "Cancel", Atspi.Role.PUSH_BUTTON))
    click_widget(edit_dlg, cancel_btn)
    wait_for("Edit Action dialog closed", lambda: find_thunar_window(desktop, "Edit Action") is None)
    print("  [ok] Double-click opened Edit Action dialog cleanly")

    # 5. Escape when NOT dragging closes Custom Actions dialog
    focus_window(dlg)
    press("KEY_ESC")
    wait_for("Custom Actions dialog closed by Escape", lambda: find_thunar_window(desktop, "Custom Actions") is None)
    print("  [ok] Escape when idle closed Custom Actions dialog")


def run_tests(thunar_bin: str, screenshot_dir: Path | None, skip_uca: bool) -> None:
    config, desktop = start_session()
    uca_path = seed_uca_xml(config)

    test_dir = Path.home() / "ReorderDialogsTest"
    test_dir.mkdir()
    (test_dir / "alpha.txt").write_text("hello\n", encoding="utf-8")
    (test_dir / "beta.md").write_text("world\n", encoding="utf-8")

    # Configure Thunar to open in Details view with menubar visible so View/Edit menus are reachable
    xfconf = config / "xfce4/xfconf/xfce-perchannel-xml/thunar.xml"
    xfconf.parent.mkdir(parents=True, exist_ok=True)
    xfconf.write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<channel name="thunar" version="1.0">\n'
        '  <property name="last-view" type="string" value="ThunarDetailsView"/>\n'
        '  <property name="last-menubar-visible" type="bool" value="true"/>\n'
        '  <property name="last-window-width" type="int" value="1000"/>\n'
        '  <property name="last-window-height" type="int" value="700"/>\n'
        '  <property name="last-window-maximized" type="bool" value="false"/>\n'
        "</channel>\n",
        encoding="utf-8",
    )

    log_path = RUNTIME / "thunar.log"
    try:
        with log_path.open("w+") as log:
            proc = launch(
                thunar_bin, str(test_dir), log=log,
                NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals",
            )
            main_win = wait_for("Thunar window", lambda: find_thunar_window(desktop, "ReorderDialogsTest", roles=(Atspi.Role.FRAME,)))
            focus_window(main_win)

            test_column_editor(desktop, main_win, screenshot_dir)
            test_toolbar_editor(desktop, main_win, screenshot_dir)
            if not skip_uca:
                test_uca_chooser(desktop, main_win, uca_path, screenshot_dir)

            stop_proc(proc)
            time.sleep(0.2)
    except Exception:
        try:
            print("DEBUG views:", [(v["title"], v["mapped"]) for v in wayfire("window-rules/list-views")])
            app = find_thunar_app(desktop)
            if app:
                print("DEBUG app children:", [(app.get_child_at_index(i).get_name(), app.get_child_at_index(i).get_role()) for i in range(app.get_child_count())])
            if (RUNTIME / "thunar.log").exists():
                print("DEBUG thunar.log:\n" + (RUNTIME / "thunar.log").read_text(errors="replace"))
        except Exception as diag_err:
            print("DEBUG error:", diag_err)
        raise

    # Light mode visual verification capture
    if screenshot_dir is not None:
        print("Capturing Light mode visual screenshots...")
        install_theme_mode(config, "light")
        with (RUNTIME / "thunar-light.log").open("w+") as log:
            proc_light = launch(
                thunar_bin, str(test_dir), log=log,
                NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals",
            )
            main_win = wait_for("Thunar light window", lambda: find_thunar_window(desktop, "ReorderDialogsTest", roles=(Atspi.Role.FRAME,)))
            focus_window(main_win)

            open_menu_item(main_win, "View", "Configure Columns")
            dlg = wait_for("Light Columns dialog", lambda: find_thunar_window(desktop, "Configure Columns in the Detailed List View"))
            focus_window(dlg)
            capture_window_shot(dlg, screenshot_dir / "thunar-column-editor-light.png")
            close_btn = wait_for("Close button", lambda: find(dlg, "Close", Atspi.Role.PUSH_BUTTON))
            click_widget(dlg, close_btn)
            wait_for("Light Columns closed", lambda: find_thunar_window(desktop, "Configure Columns in the Detailed List View") is None)

            if not skip_uca:
                open_menu_item(main_win, "Settings", "Configure custom actions")
                dlg = wait_for("Light Custom Actions dialog", lambda: find_thunar_window(desktop, "Custom Actions"))
                focus_window(dlg)
                capture_window_shot(dlg, screenshot_dir / "thunar-uca-chooser-light.png")
                press("KEY_ESC")
                wait_for("Light Custom Actions closed", lambda: find_thunar_window(desktop, "Custom Actions") is None)

            stop_proc(proc_light)

    print("ALL REORDERABLE DIALOG TESTS PASSED")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("thunar_bin", nargs="?", default="/usr/bin/thunar")
    parser.add_argument("--screenshots", type=Path, default=None)
    parser.add_argument("--skip-uca", action="store_true")
    args = parser.parse_args()

    try:
        run_tests(args.thunar_bin, args.screenshots, args.skip_uca)
        return 0
    finally:
        for proc in list(children):
            stop_proc(proc)


if __name__ == "__main__":
    raise SystemExit(main())
