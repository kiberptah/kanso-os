#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_tray_drawer.py /usr/bin/sfwbar"""

from configparser import ConfigParser
from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import subprocess
import threading
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import call, run_session, wait_for


def bar_config(edge, max_size=100):
    vertical = edge in ("left", "right")
    flow = "bottom" if vertical else "right"
    axis = "cols" if vertical else "rows"
    return f"""#Api2
Set ThicknessHint = "53px"
bar {{
  edge = "{edge}"
  layer = "top"
  size = "{max_size}%"
  locked = true
  overflow = "tray"
  css = "* {{ -GtkWidget-direction: {flow}; }}"
  taskbar {{
    style = "taskbar"
    {axis} = 1
    css = "* {{ -GtkWidget-direction: {flow}; }}"
    icons = true
    labels = false
  }}
  label {{ css = "* {{ -GtkWidget-{'v' if vertical else 'h'}expand: true; }}" }}
  tray {{
    style = "tray"
    {axis} = 1
    sort = false
    css = "* {{ -GtkWidget-direction: {flow}; }}"
  }}
}}
#CSS
window {{ -GtkWidget-direction: {edge}; min-{'width' if vertical else 'height'}: 53px;
          background-color: @kanso_bg_bar; color: @kanso_fg; }}
grid#ebox revealer, grid#ebox revealer > box {{
  -GtkWidget-hexpand: true; -GtkWidget-vexpand: true; -GtkWidget-halign: fill; -GtkWidget-valign: fill;
}}
grid#layout, grid#taskbar, grid#tray {{ -GtkWidget-direction: {flow}; }}
button#tray_item {{ margin: 1px; padding: 4px; background: transparent; }}
button#tray_item.passive {{ -GtkWidget-visible: false; }}
button#tray_item image {{ min-width: 25px; min-height: 25px; -ScaleImage-symbolic: false; }}
"""


def tray_items():
    from gi.repository import Gio, GLib

    iface = "org.kde.StatusNotifierItem"
    watcher = "org.kde.StatusNotifierWatcher"
    xml = f"""<node><interface name="{iface}">
      <method name="Activate"><arg type="i"/><arg type="i"/></method>
      <method name="ContextMenu"><arg type="i"/><arg type="i"/></method>
      <method name="SecondaryActivate"><arg type="i"/><arg type="i"/></method>
      <property name="XAyatanaLabel" type="s" access="read"/>
      <property name="Id" type="s" access="read"/>
      <property name="ItemIsMenu" type="b" access="read"/>
      <property name="IconPixmap" type="a(iiay)" access="read"/>
      <property name="Status" type="s" access="read"/>
    </interface></node>"""
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    info = Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0]
    items = {}
    calls = []

    def invoke(bus, sender, path, iface, method, args, invocation):
        calls.append((path, method))
        invocation.return_value(None)

    def get_property(bus, sender, path, iface, name):
        return items[path][name]

    for path, name, rgb in [("/App", "Probe", (0, 32, 255)), ("/Network", "nm-applet", (0, 255, 32)),
                            ("/Second", "Second", (255, 210, 0)), ("/Third", "Third", (130, 130, 130)),
                            ("/Media", "kanso-media", (255, 210, 0)),
                            ("/Fourth", "Fourth", (112, 112, 112))]:
        pixmap = GLib.Variant("a(iiay)", [(24, 24, bytes((255, *rgb)) * 24**2)])
        items[path] = {"XAyatanaLabel": GLib.Variant("s", "00:01" if name == "kanso-media" else ""),
                       "Id": GLib.Variant("s", name), "ItemIsMenu": GLib.Variant("b", False),
                       "IconPixmap": pixmap,
                       "Status": GLib.Variant("s", "Active")}
        bus.register_object(path, info, invoke, get_property, None)

    def register(*paths):
        wait_for(lambda: bus.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "NameHasOwner", GLib.Variant("(s)", (watcher,)), None, 0, 1000, None).unpack()[0], "watcher")
        for path in paths:
            bus.call_sync(watcher, "/StatusNotifierWatcher", watcher, "RegisterStatusNotifierItem",
                          GLib.Variant("(s)", (path,)), None, 0, 1000, None)

    def status(value, path="/App"):
        items[path]["Status"] = GLib.Variant("s", value)
        bus.emit_signal(None, path, iface, "NewStatus", GLib.Variant("(s)", (value,)))

    def timer(label):
        items["/Media"]["XAyatanaLabel"] = GLib.Variant("s", label)
        bus.emit_signal(None, "/Media", iface, "XAyatanaNewLabel", GLib.Variant("(ss)", (label, "")))

    return register, status, calls, timer


def center(points):
    return tuple((min(axis) + max(axis)) // 2 for axis in zip(*points))


def check_chevron(points, edge, opened):
    # The tip is the middle of the stroke across the bar's length. Compare
    # its depth with both ends so a horizontal glyph on a side bar fails.
    assert points, (edge, opened, "no chevron")
    length, depth = zip(*points)
    if edge in ("left", "right"):
        length, depth = depth, length
    mid = (min(length) + max(length)) / 2
    radius = max(length) - mid
    height = max(depth) - min(depth)
    assert 3 <= radius <= 16 and 2 <= height < 2 * radius, (edge, radius, height)
    tip = [d for l, d in zip(length, depth) if abs(l - mid) <= radius * 0.25]
    ends = [d for l, d in zip(length, depth) if abs(l - mid) >= radius * 0.75]
    delta = sum(tip) / len(tip) - sum(ends) / len(ends)
    inward = 1 if edge in ("top", "left") else -1
    assert delta * inward * (-1 if opened else 1) > 1, (edge, opened, delta)


def exercise(binary, runtime, display, control, path):
    from gi.repository import GLib

    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = Path(__file__).resolve().parents[2] / "configs/skel/.config"
    for folder in ("kanso", "gtk-3.0"):
        shutil.copytree(skel / folder, config / folder, dirs_exist_ok=True)
    # Use a distinctive accent for the drop indicators in the test theme.
    with (config / "kanso/tokens-dark.css").open("a") as tokens:
        tokens.write("\n@define-color kanso_accent #ff00ff;\n@define-color kanso_accent_hover #00ffff;\n@define-color kanso_accent_edge #ff00ff;\n")
    (Path.home() / ".config").symlink_to(config)
    bar = config / "sfwbar/sfwbar.config"
    bar.parent.mkdir(exist_ok=True)
    prefs = bar.with_name("tray-icons.ini")
    order = bar.with_name("tray-order.conf")
    key = b"sni:Probe".hex()
    settings = runtime / "kanso-settings"
    settings.write_text('#!/bin/sh\necho "$@" > "$XDG_RUNTIME_DIR/settings-args"\n')
    settings.chmod(0o700)
    libdir = binary.parent if (binary.parent / "libsfwbar.so").exists() else binary.parent.parent / "lib/sfwbar"
    env = dict(os.environ, WAYLAND_DISPLAY=display, LD_LIBRARY_PATH=str(libdir), GIO_USE_VFS="local",
               PATH=f"{runtime}:{os.environ['PATH']}")
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)
    register, status, calls, timer = tray_items()
    loop = GLib.MainLoop()
    thread = threading.Thread(target=loop.run)
    thread.start()

    def view(name="kanso-extruded-flyout"):
        return next(({k: int(i) for k, i in v["geometry"].items()} for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == name and v["geometry"]["width"] > 0), None)

    def capture(rect, *, cursor=False):
        geometry = "{x},{y} {width}x{height}".format(**rect)
        args = ["grim", "-t", "ppm", "-g", geometry]
        if cursor:
            args.append("-c")
        ppm = subprocess.check_output([*args, "-"], env=env, timeout=3)
        raw = ppm.split(b"\n", 3)[3]
        assert len(raw) == rect["width"] * rect["height"] * 3
        marks = {"arrow": [], "app": [], "network": [], "alert": [], "second": [], "cue": [], "fill": [], "frame": []}
        for index, (r, g, b) in enumerate(zip(raw[::3], raw[1::3], raw[2::3])):
            x, y = index % rect["width"], index // rect["width"]
            inset = min(x, y, rect["width"] - x, rect["height"] - y)
            if inset < 4:
                if r > 180 and b > 180 and g < 100:
                    marks["frame"].append((x, y))
                continue
            point = (x + rect["x"], y + rect["y"])
            if r > 175 and g > 175 and b > 175:
                marks["arrow"].append(point)
            elif b > 180 and g < 100 and r < 100:
                marks["app"].append(point)
            elif g > 180 and b < 100 and r < 100:
                marks["network"].append(point)
            elif r > 190 and g < 155 and b < 155:
                marks["alert"].append(point)
            elif r > 190 and g > 180 and b < 100:
                marks["second"].append(point)
            elif r < 100 and g > 180 and b > 180:
                marks["fill"].append(point)
            elif r > 180 and b > 180 and g < 100:
                marks["cue"].append(point)
        return marks

    def move(x, y):
        call(control, "stipc/move_cursor", x=x, y=y)
        time.sleep(0.07)

    def click(point, button="BTN_LEFT"):
        move(*point)
        call(control, "stipc/feed_button", combo=button, mode="full")

    def keypress(name):
        for pressed in (True, False):
            call(control, "stipc/feed_key", key=name, state=pressed)

    def configure(values):
        temp = prefs.with_suffix(".tmp")
        temp.write_text("[tray]\n" + values + "\n")
        temp.replace(prefs)

    def preference():
        ini = ConfigParser()
        ini.read(prefs)
        return ini.get("icons", key, fallback=None)

    @contextmanager
    def drag(start, end, *, steps=6, stop=None):
        move(*start)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="press")
        try:
            for step in range(1, (stop or steps) + 1):
                move(*(a + (b - a) * step // steps for a, b in zip(start, end)))
            yield
        finally:
            call(control, "stipc/feed_button", combo="BTN_LEFT", mode="release")

    def reorder(rect, peer):
        def positions():
            marks = capture(rect)
            return center(marks["app"]), center(marks[peer])

        def follows(region, target):
            icon = capture(region, cursor=True)["app"]
            return len(icon) > 100 and all(abs(a - b) <= 3 for a, b in zip(center(icon), target))

        def precedes_peer(contents):
            other = "sni:Second" if peer == "second" else "sni:nm-applet"
            return contents.index("sni:Probe") < contents.index(other)

        start, end = positions()
        saved = order.read_text()
        placement = preference()
        desktop = dict(x=260, y=260, width=80, height=80)
        # One fast motion crossing the button boundary must suffice without
        # another nudge. Repeat more gradually for the committed reorder.
        with drag(start, end, steps=1):
            wait_for(lambda: center(capture(rect)[peer]) == start, f"{peer} moved before release")
            wait_for(lambda: follows(rect, end), "icon followed cursor over peer")
            assert order.read_text() == saved, "saved tentative order"
            move(300, 300)
            wait_for(lambda: follows(desktop, (300, 300)), "icon followed cursor off tray")
            assert not capture(rect)["app"], "duplicate icon left behind"
        wait_for(lambda: positions() == (start, end), "cancel restored original slots")
        assert preference() == placement and order.read_text() == saved
        assert not capture(desktop, cursor=True)["app"], "drag cursor remained after release"
        with drag(start, end):
            wait_for(lambda: center(capture(rect)[peer]) == start, f"{peer} made room for drop")
        wait_for(lambda: positions() == (end, start), "reorder committed")
        assert precedes_peer(order.read_text()) != precedes_peer(saved) and preference() == placement
        return end, start

    def check_no_caption(point, edge):
        # The old caption occupied the desktop-facing area beside the tile.
        # Compositing the drag cursor must leave that area clear.
        x, y = point
        region = dict(x=x + 32 if edge == "left" else x - 160,
                      y=y - 6 if edge == "top" else y - 34, width=128, height=40)
        plain = capture(region)["cue"]
        assert capture(region, cursor=True)["cue"] == plain, f"{edge} unexpected drag caption"

    def preview(rect, peer, expected):
        def settled():
            marks = capture(rect)
            if len(marks["cue"]) < 150 or not marks["app"] or not marks[peer]:
                return None
            pos = center(marks["app"]), center(marks[peer])
            return pos if pos == expected else None

        return wait_for(settled, f"highlighted preview and shifted {peer} at {expected}")

    try:
        for edge, size in (("bottom", 100), ("top", 100), ("left", 100), ("right", 100), ("bottom", 8)):
            move(300, 300)
            bar.write_text(bar_config(edge, size))
            if size < 100:
                # All three icons prefer the bar, but at 8% of the headless
                # output they cannot fit. They should share the same drawer.
                configure("hide-new=false")
            proc = subprocess.Popen([binary, "-f", bar], env=env)
            try:
                rect = wait_for(lambda: view("sfwbar"), "taskbar")
                register("/App", "/Network")
                if size < 100:
                    register("/Second")
                    wait_for(lambda: capture(rect)["arrow"], "tray overflow")
                    time.sleep(0.3)
                    outside = capture(rect)
                    check_chevron(outside["arrow"], edge, False)
                    click(center(outside["arrow"]))
                    panel = wait_for(view, "overflow drawer")
                    time.sleep(0.3)
                    inside = capture(panel)
                    for item in ("app", "network", "second"):
                        assert bool(inside[item]) != bool(outside[item]), item
                    assert preference() is None, "overflow overwrote a preference"
                    print("PASS temporary overflow uses the drawer without losing icons")
                    continue
                wait_for(lambda: capture(rect)["network"], "automatic network icon")
                time.sleep(0.25)
                anchor = center(capture(rect)["network"])
                status("Passive", "/Media")
                register("/Media")
                wait_for(lambda: "sni:kanso-media" in order.read_text(), "recorder registered")
                status("Active", "/Media")
                wait_for(lambda: capture(rect)["second"], "recording indicator")
                for label in ("00:01", "11:11", "100:00"):
                    timer(label)
                    time.sleep(0.3)
                    frame = capture(rect)
                    assert frame["second"] and center(frame["network"]) == anchor, (edge, label)
                    assert view("sfwbar") == rect
                status("Passive", "/Media")
                wait_for(lambda: not capture(rect)["second"], "recorder stopped")
                time.sleep(0.25)
                initial = capture(rect)
                assert center(initial["network"]) == anchor, edge
                print(f"PASS {edge} stable tray during recording")
                assert initial["arrow"] and not initial["app"] and not view(), edge
                check_chevron(initial["arrow"], edge, False)
                trigger = center(initial["arrow"])
                axis, span = ("x", "width") if edge in ("left", "right") else ("y", "height")
                assert abs(trigger["xy".index(axis)] - rect[axis] - rect[span] // 2) <= 2
                click(trigger)
                panel = wait_for(view, "drawer")
                time.sleep(0.3)
                check_chevron(capture(rect)["arrow"], edge, True)
                first, second = (rect, panel) if edge in ("top", "left") else (panel, rect)
                assert abs(first[axis] + first[span] - second[axis]) <= 1, (edge, rect, panel)
                assert capture(panel)["app"], edge
                click(trigger)
                wait_for(lambda: not view(), "close drawer")
                check_chevron(capture(rect)["arrow"], edge, False)
                click(trigger)
                wait_for(view, "open for keyboard dismissal")
                time.sleep(0.3)
                keypress("KEY_ESC")
                wait_for(lambda: not view(), "Escape closed drawer")
                print(f"PASS {edge} chevron direction, docking, visibility and toggle")
                move(300, 300)
                status("Passive")
                wait_for(lambda: not capture(rect)["arrow"], "passive app removed")
                status("Active")
                wait_for(lambda: capture(rect)["arrow"], "active app restored")
                status("NeedsAttention")
                wait_for(lambda: capture(rect)["alert"], "hidden app alert")
                click(trigger)
                panel = wait_for(view, "attention drawer")
                time.sleep(0.3)
                attention = capture(panel)
                assert attention["app"] and attention["alert"], "use normal icon when attention icon is absent"
                assert not capture(rect)["alert"], "dot should move into drawer"
                click(trigger)
                wait_for(lambda: not view(), "close attention drawer")
                configure("attention=false")
                wait_for(lambda: not capture(rect)["alert"], "disabled dot")
                configure("attention=true")
                wait_for(lambda: capture(rect)["alert"], "enabled dot")
                status("Active")
                wait_for(lambda: not capture(rect)["alert"], "app cleared alert")
                configure("hide-new=false")
                wait_for(lambda: capture(rect)["app"], "app visible by default")
                assert not capture(rect)["arrow"], "empty drawer still visible"
                configure(f"hide-new=false\n[icons]\n{key}=hide")
                wait_for(lambda: capture(rect)["arrow"], "hidden app")
                click(trigger, "BTN_RIGHT")
                args = runtime / "settings-args"
                wait_for(args.exists, "open tray settings")
                assert args.read_text().strip() == "--page taskbar#tray-icons"
                args.unlink()
                click(trigger)
                wait_for(view, "open for keyboard activation")
                time.sleep(0.3)
                keypress("KEY_TAB")
                keypress("KEY_ENTER")
                wait_for(lambda: ("/App", "Activate") in calls and not view(), "keyboard activation")
                calls.clear()
                for button, action in [("BTN_LEFT", "Activate"), ("BTN_RIGHT", "ContextMenu"),
                                       ("BTN_MIDDLE", "SecondaryActivate")]:
                    click(trigger)
                    panel = wait_for(view, "reopen")
                    time.sleep(0.3)
                    click(center(capture(panel)["app"]), button)
                    wait_for(lambda: ("/App", action) in calls, action)
                    click((300, 300))
                    wait_for(lambda: not view(), "dismiss after activation")
                calls.clear()
                configure("hide-new=true")
                print("PASS live visibility rules, hidden app alert and app activation")

                register("/Second")
                wait_for(lambda: "sni:Second" in order.read_text(), "new tray item")
                click(trigger)
                panel = wait_for(view, "drawer before pin")
                time.sleep(0.3)
                inside = capture(panel)
                assert inside["app"] and inside["second"]
                start, end = reorder(panel, "second")
                # If the grabbed icon disappears, the release may land on
                # its neighbor. It must neither activate nor reorder it.
                with drag(start, end, stop=4):
                    status("Passive")
                    wait_for(lambda: view() and not capture(panel, cursor=True)["app"], "dragged icon disappeared")
                    status("Active")
                    wait_for(lambda: capture(panel)["app"] and center(capture(panel)["app"]) == start,
                             "saved order after interrupted drag")
                time.sleep(0.3)
                assert not calls and view(), "interrupted drag activated another icon"
                network = center(initial["network"])
                vertical = edge in ("left", "right")
                with drag(start, network):
                    step = (0, 37) if vertical else (37, 0)
                    earlier = tuple(a-b for a, b in zip(network, step))
                    preview(rect, "network", (network, earlier))
                    move(*earlier)
                    preview(rect, "network", (earlier, network))
                    move(*network)
                    landing = preview(rect, "network", (network, earlier))
                    check_no_caption(network, edge)
                    assert preference() is None, "pinned before release"
                wait_for(lambda: preference() == "show" and capture(rect)["app"], "drag out to pin")
                click((300, 300))
                wait_for(lambda: not view(), "close before drag")
                pinned = capture(rect)
                assert (center(pinned["app"]), center(pinned["network"])) == landing
                assert not pinned["cue"], "preview survived release"
                pinned, _ = reorder(rect, "network")
                arrow = center(capture(rect)["arrow"])
                with drag(pinned, arrow):
                    fill = wait_for(lambda: capture(rect)["fill"], "highlighted chevron")
                    assert len(fill) > 400 and all(abs(a - b) <= 3 for a, b in zip(center(fill), arrow))
                    assert not capture(rect)["cue"], "unexpected chevron outline"
                    panel = wait_for(view, "drag hover opened drawer")
                    time.sleep(0.3)
                    drawer = capture(panel)
                    assert not drawer["frame"], "unexpected drawer outline"
                    first, last = center(drawer["app"]), center(drawer["second"])
                    assert first != last
                    move(*last)
                    preview(panel, "second", (last, first))
                    move(*first)
                    preview(panel, "second", (first, last))
                    move(300, 300)
                    wait_for(lambda: not capture(view())["cue"] and not capture(rect)["fill"]
                             and not capture(rect)["cue"], "left drop target")
                    assert preference() == "show", "hid before release"
                    move(*arrow)
                    check_no_caption(arrow, edge)
                wait_for(lambda: preference() == "hide" and not capture(rect)["app"], "drop on arrow")
                wait_for(lambda: not view(), "drag hover dismissed")
                click(center(capture(rect)["arrow"]))
                reopened = wait_for(view, "reopen after transfer")
                time.sleep(0.3)
                hidden = capture(reopened)
                assert (center(hidden["app"]), center(hidden["second"])) == (first, last)
                assert not hidden["cue"]
                click((300, 300))
                wait_for(lambda: not view(), "close after transfer")
                if edge == "bottom":
                    # Four hidden items grow a second row while dragging the
                    # last visible item. Drop onto a specific occupied cell.
                    register("/Third", "/Fourth")
                    wait_for(lambda: "sni:Fourth" in order.read_text(), "four drawer icons")
                    time.sleep(0.3)
                    outside = capture(rect)
                    with drag(center(outside["network"]), center(outside["arrow"])):
                        expanded = wait_for(view, "wrapped preview")
                        time.sleep(0.3)
                        assert expanded["height"] > reopened["height"] + 20
                        before = capture(expanded)
                        target = center(before["app"])
                        move(*target)
                        wait_for(lambda: center(capture(expanded)["network"]) == target,
                                 "network preview in selected cell")
                        time.sleep(0.3)
                        during = capture(expanded)
                        assert during["cue"] and center(during["app"]) != target
                    wait_for(lambda: not view() and not capture(rect)["network"], "network moved")
                    click(center(capture(rect)["arrow"]))
                    final = wait_for(view, "reopen wrapped drawer")
                    time.sleep(0.3)
                    after = capture(final)
                    for name in ("app", "second", "network"):
                        assert center(after[name]) == center(during[name]), (name, expanded, final)
                    click((300, 300))
                    wait_for(lambda: not view(), "close wrapped drawer")
                    configure("hide-new=true")
                assert not calls, "drag triggered an app action"
                print(f"PASS {edge} floating drag, live reorder, cancel, transfer indicators and saved preferences")
            finally:
                proc.terminate()
                proc.wait(timeout=4)
                wait_for(lambda: not view("sfwbar"), "bar exit")
    finally:
        loop.quit()
        thread.join(timeout=3)


if __name__ == "__main__":
    run_session(exercise)
