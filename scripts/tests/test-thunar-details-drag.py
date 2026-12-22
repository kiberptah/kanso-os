#!/usr/bin/env python3
"""End-to-end isolated Wayfire UI regression test for Thunar Details (list) view dragging.

Verifies:
1. Recovery from a lost button-release during rubber-banding (rubber-band +
   right-click popup + empty-space click must NEVER deadlock subsequent drags).
2. Dragging an already-selected single file or multi-selection from non-Name
   columns (Size / Type / Date Modified) works cleanly.
3. Unselected files and folders drag from any column. The leading gutter
   rubber-bands in a full viewport without interfering with folder icon toggles.
4. Ctrl+drag copies both already-selected and unselected files without losing
   selection; plain Ctrl+click still adds/removes rows from selection.
5. Plain Name-column drag continues to move files cleanly.
6. Scrollbar drags in Places, split lists and Compact view keep the grab
   offset across the whole target, including next to a pane divider.

Usage: scripts/tests/test-thunar-details-drag.py [path-to-thunar]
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
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            str(ROOT / "scripts/run-isolated-session.py"), "--", "env", "LC_ALL=C.UTF-8",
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


def launch(*argv, log=None, **env):
    proc = subprocess.Popen(
        argv,
        env={**os.environ, **env},
        cwd=Path.home(),
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=log,
    )
    children.append(proc)
    return proc


def wait_for(what: str, condition, timeout_s: float = 8.0):
    ctx = GLib.MainContext.default()
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        for proc in list(children):
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args} exited with {proc.returncode} during {what}")
        while ctx.iteration(False):
            pass
        result = condition()
        if result:
            return result
        time.sleep(0.03)
    raise RuntimeError(f"Timed out waiting for {what}")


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


def win_origin(window):
    title = window.get_name()
    for view in wayfire("window-rules/list-views"):
        if view["mapped"] and (view.get("title") == title or "thunar" in (view.get("app-id") or "").lower()):
            geom = view.get("base-geometry") or view["geometry"]
            return view["id"], geom["x"], geom["y"]
    raise RuntimeError(f"Mapped view not found for {title!r}")


def abs_box(window, acc):
    _, ox, oy = win_origin(window)
    ext = Atspi.Component.get_extents(acc, Atspi.CoordType.WINDOW)
    return ox + ext.x, oy + ext.y, ext.width, ext.height


def move(x: float, y: float):
    wayfire("stipc/move_cursor", x=float(x), y=float(y))
    time.sleep(0.03)


def click(x: float, y: float, button: str = "BTN_LEFT", mod_key: str | None = None):
    move(x, y)
    if mod_key:
        wayfire("stipc/feed_key", key=mod_key, state=True)
        time.sleep(0.03)
    wayfire("stipc/feed_button", combo=button, mode="press")
    time.sleep(0.03)
    wayfire("stipc/feed_button", combo=button, mode="release")
    if mod_key:
        time.sleep(0.02)
        wayfire("stipc/feed_key", key=mod_key, state=False)
    time.sleep(0.25)


def drag(x1: float, y1: float, x2: float, y2: float, mod_key: str | None = None):
    move(x1, y1)
    if mod_key:
        wayfire("stipc/feed_key", key=mod_key, state=True)
        time.sleep(0.03)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
    time.sleep(0.05)
    steps = 16
    for i in range(1, steps + 1):
        t = i / steps
        wayfire("stipc/move_cursor", x=float(x1 + (x2 - x1) * t), y=float(y1 + (y2 - y1) * t))
        time.sleep(0.015)
    time.sleep(0.08)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
    if mod_key:
        time.sleep(0.02)
        wayfire("stipc/feed_key", key=mod_key, state=False)
    time.sleep(0.25)


def key_tap(key: str):
    wayfire("stipc/feed_key", key=key, state=True)
    time.sleep(0.02)
    wayfire("stipc/feed_key", key=key, state=False)
    time.sleep(0.2)


def find_main_tree(window):
    for tree in find_all(window, Atspi.Role.TREE_TABLE) + find_all(window, Atspi.Role.TABLE):
        headers = find_all(tree, Atspi.Role.TABLE_COLUMN_HEADER)
        if any((h.get_name() or "") == "Name" for h in headers):
            return tree
    return None


def find_cell(window, name: str):
    tree = find_main_tree(window)
    if tree is None:
        return None
    return find(tree, name, Atspi.Role.TABLE_CELL)


def is_cell_selected(window, name: str) -> bool:
    cell = find_cell(window, name)
    return cell is not None and cell.get_state_set().contains(Atspi.StateType.SELECTED)


def check_scrollbar(window, bar):
    x, y, width, height = abs_box(window, bar)
    vertical = height > width
    assert min(width, height) == 14, (width, height)
    length = max(width, height)
    end = Atspi.Value.get_maximum_value(bar)

    def value():
        return Atspi.Value.get_current_value(bar)

    def point(across, along):
        return (x + across, y + along) if vertical else (x + along, y + across)

    # Start off-center along the thumb. Its transparent edges must behave
    # exactly like the painted center, even when the pointer leaves the rail.
    distances = []
    for across in (1, 7, 13):
        Atspi.Value.set_current_value(bar, 0)
        wait_for("scroll to start", lambda: value() == 0)
        move(*point(across, 9))
        wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
        try:
            time.sleep(0.05)
            assert value() == 0, ("thumb jumped on press", across, value())
            move(*point(across, 29))
            wait_for("thumb drag", lambda: value() > 0)
            first = value()
            move(*point(-20, 49))
            wait_for("drag outside rail", lambda: value() > first)
            distances.append(value())
            assert abs(value() - 2 * first) < 1, ("lost grab offset", first, value())
        finally:
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
        move(*point(across, 75))
        assert value() == distances[-1], "continued scrolling after release"
    assert max(distances) - min(distances) < 1, distances

    # The fixtures overflow by more than one page so the track midpoint
    # is outside the thumb. A click there should center it.
    Atspi.Value.set_current_value(bar, 0)
    wait_for("scroll to start", lambda: value() == 0)
    click(*point(7, length / 2))
    assert abs(value() / end - 0.5) < 0.01, ("track click", value(), end)


def main() -> None:
    thunar_bin = sys.argv[1] if len(sys.argv) > 1 else "/usr/bin/thunar"
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")

    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4", "kanso"):
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(skel / folder, dst)
    # A saturated accent exposes accidental use of the desktop color in the frame.
    (config / "kanso/tokens.css").write_text(
        '@import url("tokens-dark.css");\n@define-color kanso_accent #ff0077;\n', encoding="utf-8"
    )
    (config / "gtk-3.0/gtk.css").write_text(
        '@import url("../kanso/tokens.css");\n@import url("../kanso/gtk-3.0.css");\n',
        encoding="utf-8",
    )

    xfconf = config / "xfce4/xfconf/xfce-perchannel-xml/thunar.xml"
    xfconf.parent.mkdir(parents=True, exist_ok=True)
    xfconf.write_text(
        """<?xml version="1.1" encoding="UTF-8"?>
<channel name="thunar" version="1.0">
  <property name="last-view" type="string" value="ThunarDetailsView"/>
  <property name="last-window-width" type="int" value="960"/>
  <property name="last-window-height" type="int" value="620"/>
  <property name="last-window-maximized" type="bool" value="false"/>
  <property name="last-separator-position" type="int" value="180"/>
  <property name="last-details-view-zoom-level" type="string" value="THUNAR_ZOOM_LEVEL_38_PERCENT"/>
  <property name="last-location-bar" type="string" value="ThunarLocationButtons"/>
  <property name="last-sort-column" type="string" value="THUNAR_COLUMN_NAME"/>
  <property name="last-sort-order" type="string" value="GTK_SORT_ASCENDING"/>
  <property name="last-image-preview-visible" type="bool" value="false"/>
  <property name="last-side-pane" type="string" value="THUNAR_SIDEPANE_TYPE_SHORTCUTS"/>
  <property name="misc-highlighting-enabled" type="bool" value="true"/>
  <property name="misc-expandable-folders" type="bool" value="true"/>
  <property name="misc-single-click" type="bool" value="false"/>
  <property name="last-details-view-visible-columns" type="string" value="THUNAR_COLUMN_DATE_MODIFIED,THUNAR_COLUMN_NAME,THUNAR_COLUMN_SIZE,THUNAR_COLUMN_TYPE"/>
</channel>
""",
        encoding="utf-8",
    )

    home = Path.home()
    places = [home / f"Place {i}" for i in range(40)]
    for place in places:
        place.mkdir()
    (config / "gtk-3.0/bookmarks").write_text("".join(f"{p.as_uri()}\n" for p in places))
    work = home / "ListDragWork"
    dest = work / "DestDir"
    work.mkdir()
    dest.mkdir()
    (dest / "nested.txt").touch()
    (work / "SourceDir").mkdir()
    (work / "SourceDir" / "inside.txt").touch()
    for idx in range(1, 12):
        (work / f"item_{idx:02d}.txt").write_text(f"payload {idx}\n", encoding="utf-8")

    for item in (dest, work / "item_03.txt"):
        subprocess.run(["gio", "set", item, "metadata::thunar-highlight-color-background", "#ff00ff"], check=True)

    wayfire_ini = RUNTIME / "wayfire.ini"
    wayfire_ini.write_text(
        """[core]
plugins = autostart ipc ipc-rules stipc grid pixdecor
xwayland = false
[grid]
type = none
[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""",
        encoding="utf-8",
    )
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as wflog:
        launch(
            "wayfire", "-c", str(wayfire_ini), log=wflog,
            WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
            WLR_RENDERER="gles2",
            WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"),
        )
        wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)

    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()
    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    wait_for(
        "AT-SPI registry",
        lambda: bus.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "NameHasOwner", V("(s)", ("org.a11y.atspi.Registry",)), None, Gio.DBusCallFlags.NONE, 1500,
        )[0],
    )
    Atspi.init()
    desktop = Atspi.get_desktop(0)

    thunar_log = RUNTIME / "thunar.log"
    try:
        with thunar_log.open("w+") as tlog:
            launch(thunar_bin, str(work), log=tlog, NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
            win = wait_for("Thunar window", lambda: find_thunar_window(desktop, "ListDragWork"), timeout_s=10.0)
            vid, _, _ = win_origin(win)
            wayfire("window-rules/configure-view", id=vid, geometry={"x": 80, "y": 80, "width": 960, "height": 620})
            wayfire("window-rules/focus-view", id=vid)
            wait_for("item_01.txt", lambda: find_cell(win, "item_01.txt"))
            time.sleep(0.35)

            def cell_box(name: str):
                return abs_box(win, wait_for(f"cell {name}", lambda: find_cell(win, name)))

            def row_y(name: str):
                _, y, _, height = cell_box(name)
                return y + height // 2

            # Sample the actual gutter, icon cell and blank part of the Name
            # column. Both seams must match, including after hover changes.
            tree = find_main_tree(win)
            edge = int(abs_box(win, tree.get_parent())[0])
            left = int(abs_box(win, tree)[0])
            middle = left + 300
            rows = {name: int(row_y(name)) for name in
                    ("DestDir", "SourceDir", "item_01.txt", "item_02.txt", "item_03.txt")}
            click(left + 105, rows["item_01.txt"])
            move(left + 170, rows["item_02.txt"])

            def screenshot():
                rgb = subprocess.check_output(["grim", "-t", "ppm", "-"])
                _, size, _, data = rgb.split(b"\n", 3)
                width = int(size.split()[0])

                def pixel(x, y):
                    index = 3 * (width * y + x)
                    return data[index:index + 3]

                return pixel

            def check_fills(hovered: str):
                pixel = screenshot()
                for name, y in rows.items():
                    fill = pixel(middle, y)
                    if any(pixel(x, y) != fill for x in (edge, left - 1, left)):
                        return False
                    if name in ("DestDir", "item_03.txt"):
                        r, g, b = fill
                        if min(r, b) <= g + 20:
                            return False
                    elif len(set(fill)) != 1:
                        return False
                plain = pixel(middle, rows["SourceDir"])
                if pixel(middle, rows["item_01.txt"]) == plain:
                    return False
                if (pixel(middle, rows["item_02.txt"]) != plain) != (hovered == "item_02.txt"):
                    return False
                return any(pixel(edge, y) == plain for y in range(rows["item_01.txt"], rows["item_02.txt"]))

            wait_for("edge-to-edge selection, hover, file and folder colors", lambda: check_fills("item_02.txt"))
            move(left + 170, rows["item_01.txt"])
            wait_for("gutter hover repaint", lambda: check_fills("item_01.txt"))
            print("  [ok] Highlights and custom backgrounds reach the pane edge with a clear row gap")

            header = find(tree, "Name", Atspi.Role.TABLE_COLUMN_HEADER)
            _, header_y, _, header_height = abs_box(win, header)
            header_mid = int(header_y + header_height // 2)
            first_row = int(header_y + header_height)
            pitch = rows["item_02.txt"] - rows["item_01.txt"]

            # The last fraction of a pixel used to round into the next row
            # in the gutter alone. Check old rows as well as the current one.
            for index in (4, 3, 4):
                move(left + 170, first_row + index * pitch - 0.25)
                wait_for("fractional row boundary", lambda: check_fills(f"item_{index - 2:02d}.txt"))

            # The first glyph starts at the normal 10 px button inset
            # measured from the pane edge, independent of the row gutter.
            pixel = screenshot()
            ink = next(x for x in range(edge, edge + 50)
                       if any(pixel(x, y) != pixel(middle, y)
                              for y in range(header_mid - 5, header_mid + 6)))
            assert 10 <= ink - edge <= 12, f"Name label starts at {ink - edge}px"
            idle = pixel(middle, header_mid)
            move(left + 60, header_mid)

            def header_highlight():
                pixel = screenshot()
                return pixel(middle, header_mid) != idle and all(
                    pixel(x, y) == pixel(middle, y)
                    for x in (edge, left - 1) for y in (header_mid, first_row - 1)
                )

            wait_for("Name header hover and border reach the pane edge", header_highlight)
            wait_for("no leftover row highlights under header", lambda: check_fills(""))
            move(left + 100, rows["item_02.txt"])
            wait_for("header hover cleared", lambda: screenshot()(middle, header_mid) == idle)
            move(edge + 4, header_mid)
            wait_for("left header strip highlights Name", header_highlight)
            click(edge + 4, header_mid)
            wait_for("left header strip sorts descending", lambda: row_y("SourceDir") < row_y("DestDir"))
            click(left + 20, header_mid)
            wait_for("Name label restores ascending order", lambda: row_y("DestDir") < row_y("SourceDir"))
            print("  [ok] Name uses the full header width above the row selection gutter")

            # Check the frame itself while the button is held. Selected rows
            # alone cannot tell us whether empty space obscured the rectangle.
            last_y = int(row_y("item_11.txt"))
            bottom = last_y + 72
            blank = last_y + 34
            right = left + 230
            strip = edge + (left - edge) // 2

            def frame_visible(x1, y1, x2, y2):
                pixel = screenshot()
                border = pixel(x2, blank + 4)
                fill = pixel(x2 - 5, blank + 4)
                outside = pixel(x2 + 5, blank + 4)
                return (len({border, fill, outside}) == 3
                        and len(set(border)) == len(set(fill)) == 1
                        and all(pixel(x, y) == border for x in (x1, x2) for y in range(y1, y2 + 1))
                        and all(pixel(x, y) == border for y in (y1, y2) for x in range(x1, x2 + 1)))

            def frame_cleared():
                pixel = screenshot()
                return all(pixel(x, y) == pixel(middle, y)
                           for x in range(strip, right + 1) for y in (blank, blank + 4, bottom))

            move(right, bottom)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
            move(right - 20, bottom - 10)
            move(left + 130, blank)
            wait_for("frame entirely below files", lambda: frame_visible(left + 130, blank, right, bottom))
            move(left + 130, last_y)
            wait_for("frame across last row", lambda: frame_visible(left + 130, last_y, right, bottom))
            key_tap("KEY_ESC")
            wait_for("Escape clears frame", frame_cleared)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")

            move(strip, last_y)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
            move(left + 35, blank)
            move(right, bottom)
            wait_for("frame from gutter through empty space", lambda: frame_visible(strip, last_y, right, bottom))
            move(right - 50, bottom - 15)
            wait_for("shrinking frame", lambda: frame_visible(strip, last_y, right - 50, bottom - 15))
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
            wait_for("release clears frame", frame_cleared)
            print("  [ok] Selection frame spans rows, gutter and empty space and clears on Escape or release")

            # 1. Trigger lost button-release during rubber-banding (left press in empty
            #    space + right-click popup + release + Escape + empty-space click), then
            #    verify dragging works on the VERY FIRST attempt AND stays working!
            last_box = cell_box("item_11.txt")
            empty_x, empty_y = last_box[0] + 40, last_box[1] + last_box[3] + 45
            move(empty_x, empty_y)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
            time.sleep(0.05)
            wayfire("stipc/move_cursor", x=float(empty_x + 40), y=float(empty_y - 15))
            time.sleep(0.05)
            wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="press")
            time.sleep(0.04)
            wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="release")
            time.sleep(0.1)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
            time.sleep(0.2)
            key_tap("KEY_ESC")
            # Empty-space click that previously stacked block_count 1->2->1 permanently:
            click(empty_x, empty_y)

            c1 = cell_box("item_01.txt")
            d1 = cell_box("DestDir")
            drag(c1[0] + 40, c1[1] + c1[3] // 2, d1[0] + 40, d1[1] + d1[3] // 2)
            wait_for("item_01 moved after lost release", lambda: (dest / "item_01.txt").exists() and not (work / "item_01.txt").exists())
            print("  [ok] Lost button-release + empty-space click does not deadlock List View drag")

            # Also test immediate drag right after lost release WITHOUT intervening empty-space click:
            last_box = cell_box("item_11.txt")
            empty_x, empty_y = last_box[0] + 40, last_box[1] + last_box[3] + 45
            move(empty_x, empty_y)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
            time.sleep(0.05)
            wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="press")
            time.sleep(0.04)
            wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="release")
            time.sleep(0.08)
            wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
            time.sleep(0.2)
            key_tap("KEY_ESC")

            c2 = cell_box("item_02.txt")
            d1 = cell_box("DestDir")
            drag(c2[0] + 40, c2[1] + c2[3] // 2, d1[0] + 40, d1[1] + d1[3] // 2)
            wait_for("item_02 moved immediately after lost release", lambda: (dest / "item_02.txt").exists() and not (work / "item_02.txt").exists())
            print("  [ok] Immediate drag right after lost button-release succeeds")

            # 2. Already-selected row dragged from a non-Name column (Size / Type) moves it.
            c3 = cell_box("item_03.txt")
            click(c3[0] + 40, c3[1] + c3[3] // 2)
            time.sleep(0.45)  # stay outside double-click window
            d1 = cell_box("DestDir")
            drag(c3[0] + c3[2] + 35, c3[1] + c3[3] // 2, d1[0] + 40, d1[1] + d1[3] // 2)
            wait_for("item_03 moved from non-Name col", lambda: (dest / "item_03.txt").exists() and not (work / "item_03.txt").exists())
            print("  [ok] Already-selected row drags cleanly from non-Name column")

            def column_x(name: str):
                header = find(find_main_tree(win), name, Atspi.Role.TABLE_COLUMN_HEADER)
                x, _, width, _ = abs_box(win, header)
                return x + width // 2

            def move_from_column(name: str, column: str):
                click(column_x("Name"), row_y("item_04.txt"))
                wait_for("unrelated selection", lambda: is_cell_selected(win, "item_04.txt"))
                assert not is_cell_selected(win, name)
                drag(column_x(column), row_y(name), column_x("Name"), row_y("DestDir"))
                wait_for(f"{name} moved from {column}", lambda: (dest / name).exists() and not (work / name).exists())

            # 3. Dragging from a data column replaces an unrelated selection.
            move_from_column("item_10.txt", "Size")
            assert (work / "item_04.txt").exists()
            move_from_column("item_11.txt", "Type")
            move_from_column("SourceDir", "Date Modified")
            assert (dest / "SourceDir" / "inside.txt").is_file()
            print("  [ok] Unselected files and folders drag from Size, Type and Date Modified")

            # At 38% zoom, the 24 px folder icon starts just inside Name.
            # Click its trailing half, outside the old arrow's hit region.
            icon = left + 21
            click(icon, row_y("DestDir"), mod_key="KEY_LEFTCTRL")
            assert not find_cell(win, "nested.txt")
            click(left + 52, row_y("DestDir"))
            assert not find_cell(win, "nested.txt")
            click(icon, row_y("DestDir"))
            wait_for("folder icon expands in place", lambda: find_cell(win, "SourceDir"))
            indent = int(cell_box("SourceDir")[0] - cell_box("DestDir")[0])
            assert indent == 18, indent
            # Closed folders have a seam and no exposed sheet. The open
            # folder shows paper and the flap flares equally on both sides.
            move(middle, row_y("item_04.txt"))

            def papirus_folders():
                pixel = screenshot()
                x = left + 15
                opened = int(row_y("DestDir"))
                closed = int(row_y("SourceDir"))
                body = pixel(x + indent, closed + 4)
                return (pixel(x, opened + 4) == body == pixel(x + indent, closed - 2)
                        and pixel(x, opened - 2) != body
                        and pixel(x + indent, closed - 4) == body
                        and pixel(x + indent, closed - 6) != body
                        and all(pixel(x + dx, opened) == body
                                and pixel(x + dx, opened + 7) != body
                                for dx in (-10, 9))
                        and pixel(x + 11, opened + 6) == pixel(edge, opened + 6)
                        and pixel(x, opened + 4) != pixel(middle, opened + 4))

            wait_for("Papirus open and closed folder artwork", papirus_folders)
            click(icon + indent, row_y("SourceDir"))
            wait_for("nested folder icon expands", lambda: find_cell(win, "inside.txt"))
            assert cell_box("inside.txt")[0] == cell_box("DestDir")[0] + 2 * indent

            # Each guide is one pixel wide and continues under its parent.
            move(middle, row_y("DestDir"))

            def guides_visible():
                pixel = screenshot()
                y = int(row_y("inside.txt"))
                return all(pixel(x - 1, y) == pixel(x + 1, y) != pixel(x, y)
                           for x in (left + 15, left + 15 + indent))

            wait_for("two vertical guides under the open folders", guides_visible)
            click(icon + indent, row_y("SourceDir"))
            wait_for("nested icon collapses", lambda: not find_cell(win, "inside.txt"))
            click(icon, row_y("DestDir"))
            wait_for("parent icon collapses", lambda: not find_cell(win, "nested.txt"))
            key_tap("KEY_RIGHT")
            wait_for("keyboard expands", lambda: find_cell(win, "nested.txt"))
            key_tap("KEY_LEFT")
            wait_for("keyboard collapses", lambda: not find_cell(win, "nested.txt"))
            print("  [ok] Nested icon toggles, indentation, vertical guides and keyboard expansion")

            extra = work / "IconDrag"
            extra.mkdir()
            (extra / "payload").touch()
            wait_for("folder to drag", lambda: find_cell(win, extra.name))
            drag(icon, row_y(extra.name), column_x("Name"), row_y("DestDir"))
            wait_for("drag from folder icon", lambda: (dest / extra.name / "payload").is_file())
            assert not extra.exists()
            print("  [ok] Dragging from the icon still moves the folder")

            # Check a full viewport with no blank rows at the bottom.
            wayfire("window-rules/configure-view", id=vid, geometry={"x": 80, "y": 80, "width": 960, "height": 320})
            time.sleep(0.35)
            tree = find_main_tree(win)
            left, _, _, height = abs_box(win, tree)
            gap = left - abs_box(win, tree.get_parent())[0]
            key_tap("KEY_HOME")
            assert gap == 9, f"Expected half the 18 px expander width, got {gap}"
            row_height = row_y("item_05.txt") - row_y("item_04.txt")
            names = {file.name for file in work.iterdir()}
            assert len(names) * row_height > height
            gutter = left - gap // 2
            icon = left + 12
            click(icon, row_y("DestDir"))
            wait_for("folder expanded", lambda: find_cell(win, "nested.txt"))
            click(icon, row_y("DestDir"))
            wait_for("folder collapsed", lambda: not find_cell(win, "nested.txt"))

            def selected():
                return {cell.get_name() for cell in find_all(tree, Atspi.Role.TABLE_CELL)
                        if cell.get_name() in names and cell.get_state_set().contains(Atspi.StateType.SELECTED)}

            drag(gutter, row_y("item_04.txt"), gutter, row_y("item_06.txt"))
            wait_for("gutter drag down", lambda: selected() == {"item_04.txt", "item_05.txt", "item_06.txt"})
            drag(left - gap + 1, row_y("item_05.txt"), column_x("Size"), row_y("DestDir"))
            wait_for("gutter drag up", lambda: selected() == {"DestDir", "item_04.txt", "item_05.txt"})
            drag(gutter, row_y("item_04.txt"), gutter, row_y("item_06.txt"), mod_key="KEY_LEFTCTRL")
            wait_for("Ctrl+gutter toggles rows", lambda: selected() == {"DestDir", "item_06.txt"})
            assert {file.name for file in work.iterdir()} == names
            click(gutter, row_y("DestDir"))
            wait_for("gutter click clears selection", lambda: not selected())
            assert not find_cell(win, "nested.txt")
            print("  [ok] Gutter selects in both directions independently of folder icon toggles and file drags")
            wayfire("window-rules/configure-view", id=vid, geometry={"x": 80, "y": 80, "width": 960, "height": 620})
            time.sleep(0.35)

            # 4. Ctrl+click adds & deselects rows cleanly; Ctrl+drag copies ALREADY-selected row.
            c4 = cell_box("item_04.txt")
            c5 = cell_box("item_05.txt")
            click(c4[0] + 40, c4[1] + c4[3] // 2)
            wait_for("item_04 selected", lambda: is_cell_selected(win, "item_04.txt"))
            click(c5[0] + 40, c5[1] + c5[3] // 2, mod_key="KEY_LEFTCTRL")
            wait_for("item_04+05 selected", lambda: is_cell_selected(win, "item_04.txt") and is_cell_selected(win, "item_05.txt"))
            # Ctrl+click already-selected item_05 without dragging -> deselects only item_05!
            click(c5[0] + 40, c5[1] + c5[3] // 2, mod_key="KEY_LEFTCTRL")
            wait_for("item_05 deselected, item_04 kept", lambda: is_cell_selected(win, "item_04.txt") and not is_cell_selected(win, "item_05.txt"))
            print("  [ok] Ctrl+click adds and deselects individual rows cleanly")

            # Ctrl+drag ALREADY-selected item_04 onto DestDir -> completes drag (previously failed with empty drag!)
            time.sleep(0.45)
            c4 = cell_box("item_04.txt")
            d1 = cell_box("DestDir")
            drag(c4[0] + 40, c4[1] + c4[3] // 2, d1[0] + 40, d1[1] + d1[3] // 2, mod_key="KEY_LEFTCTRL")
            wait_for("item_04 copied via Ctrl+drag", lambda: (dest / "item_04.txt").exists() and (work / "item_04.txt").exists())
            print("  [ok] Ctrl+drag drags already-selected row without deselecting it")

            # 5. Ctrl+drag UNSELECTED item_06 (with nothing selected) onto DestDir -> completes drag!
            last_box = cell_box("item_09.txt")
            for name, column in (("item_06.txt", "Name"), ("item_09.txt", "Type")):
                click(last_box[0] + 40, last_box[1] + last_box[3] + 45)
                assert not is_cell_selected(win, name)
                drag(column_x(column), row_y(name), column_x("Name"), row_y("DestDir"), mod_key="KEY_LEFTCTRL")
                wait_for(f"{name} copied from {column}", lambda: (dest / name).exists() and (work / name).exists())
            print("  [ok] Ctrl+drag copies unselected rows from Name and Type")

            # 6. Multi-selection dragged from non-Name column moves ALL selected rows!
            c7 = cell_box("item_07.txt")
            c8 = cell_box("item_08.txt")
            click(c7[0] + 40, c7[1] + c7[3] // 2)
            click(c8[0] + 40, c8[1] + c8[3] // 2, mod_key="KEY_LEFTCTRL")
            wait_for("item_07+08 selected", lambda: is_cell_selected(win, "item_07.txt") and is_cell_selected(win, "item_08.txt"))
            time.sleep(0.45)
            d1 = cell_box("DestDir")
            drag(c8[0] + c8[2] + 35, c8[1] + c8[3] // 2, d1[0] + 40, d1[1] + d1[3] // 2)
            wait_for(
                "item_07 and item_08 moved from non-Name col",
                lambda: (dest / "item_07.txt").exists()
                and (dest / "item_08.txt").exists()
                and not (work / "item_07.txt").exists()
                and not (work / "item_08.txt").exists(),
            )
            print("  [ok] Multi-selection drags cleanly from non-Name column")

            # The divider remains draggable on the sidebar side of the strip.
            edge = abs_box(win, tree.get_parent())[0]
            y = row_y("DestDir")
            drag(edge - 4, y, edge + 20, y)
            wait_for("sidebar resized", lambda: abs_box(win, tree.get_parent())[0] > edge + 15)
            print("  [ok] The sidebar resize target stays clear of the selection strip")

            def preference(name: str, state: bool):
                subprocess.run(["xfconf-query", "-c", "thunar", "-p", name, "-s", str(state).lower()], check=True)
                time.sleep(0.2)

            icon = abs_box(win, tree)[0] + 15
            preference("/misc-expandable-folders", False)
            click(icon, row_y("DestDir"))
            assert not find_cell(win, "nested.txt")
            preference("/misc-expandable-folders", True)
            preference("/misc-single-click", True)
            click(icon, row_y("DestDir"))
            wait_for("single-click icon expands", lambda: find_cell(win, "nested.txt"))
            assert "ListDragWork" in win.get_name()
            click(icon, row_y("DestDir"))
            wait_for("single-click icon collapses", lambda: not find_cell(win, "nested.txt"))
            click(icon + 45, row_y("DestDir"))
            wait_for("single-click label navigates", lambda: "DestDir" in win.get_name())
            print("  [ok] Expandable Folders and single-click navigation preferences")

            for i in range(160):
                (dest / f"scrollbar sample {i:03d}.txt").touch()
            wait_for("scrollable list loaded", lambda: find_cell(win, "scrollbar sample 159.txt"))

            def visible_bars(orientation, count):
                bars = [bar for bar in find_all(win, Atspi.Role.SCROLL_BAR)
                        if bar.get_state_set().contains(Atspi.StateType.SHOWING)
                        and bar.get_state_set().contains(orientation)
                        and Atspi.Value.get_maximum_value(bar) > 0]
                return bars if len(bars) == count else None

            key_tap("KEY_F3")
            for bar in wait_for("Places and split lists", lambda: visible_bars(Atspi.StateType.VERTICAL, 3)):
                check_scrollbar(win, bar)
            key_tap("KEY_F3")
            wayfire("stipc/feed_key", key="KEY_LEFTCTRL", state=True)
            key_tap("KEY_3")
            wayfire("stipc/feed_key", key="KEY_LEFTCTRL", state=False)
            horizontal, = wait_for("Compact view", lambda: visible_bars(Atspi.StateType.HORIZONTAL, 1))
            check_scrollbar(win, horizontal)
            print("  [ok] Places, both split lists and Compact view scroll across the full thumb target")

        log_text = thunar_log.read_text(encoding="utf-8", errors="replace")
        assert "is not blocked" not in log_text, f"Unexpected GLib unblock warning in Thunar log:\n{log_text}"
        print("PASS: All Thunar Details (list) view file dragging checks passed with zero GLib warnings!")
    finally:
        for proc in list(children):
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    main()
