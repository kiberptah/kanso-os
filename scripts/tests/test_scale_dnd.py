#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_scale_dnd.py"""

from multiprocessing import get_context
import os
import time

if __package__:
    from .test_sfwbar_wayfire_session import WATCH, call, connect, receive, wait_for, wayfire_session
else:
    from test_sfwbar_wayfire_session import WATCH, call, connect, receive, wait_for, wayfire_session


LINK = "https://example.org/"
CONFIG = """[scale]
toggle = <super> KEY_TAB
include_minimized = true
layout_mode = mosaic
duration = 240ms cubic-bezier 0.25 0.2 0.4 1
inactive_alpha = 1.0
minimized_alpha = 0.85
[animate]
open_animation = none
minimize_animation = zoom
duration = 200ms circle
startup_duration = 0ms
"""


def client(display, title, messages):
    os.environ.update(WAYLAND_DISPLAY=display, GDK_BACKEND="wayland", GIO_USE_VFS="local")
    import gi
    gi.require_versions({"Gtk": "3.0", "Gdk": "3.0"})
    from gi.repository import Gdk, GLib, Gtk

    window = Gtk.Window(title=title)
    area = Gtk.DrawingArea()
    window.add(area)
    window.set_default_size(960, 600)
    targets = [Gtk.TargetEntry.new("text/uri-list", 0, 0)]
    if title == "Source":
        area.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, targets, Gdk.DragAction.COPY)

        # GTK emits drag-begin before the compositor receives start_drag.
        def started():
            window.get_display().sync()
            messages.put("begin")

        area.connect("drag-begin", lambda *_: GLib.idle_add(started))
        area.connect("drag-data-get", lambda w, ctx, data, info, t: data.set_uris([LINK]))
    else:
        area.drag_dest_set(Gtk.DestDefaults.ALL, targets, Gdk.DragAction.COPY)
        area.connect("drag-leave", lambda *_: messages.put("leave"))
        area.connect("drag-data-received", lambda w, ctx, x, y, data, info, t: messages.put(data.get_uris()))
    window.show_all()
    Gtk.main()


def exercise(display, control, path):
    def view(title):
        return next((v for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["title"] == title), None)

    def move(x, y):
        call(control, "stipc/move_cursor", x=float(x), y=float(y))

    ctx = get_context("spawn")
    messages = ctx.Queue()
    clients = []
    workarea = call(control, "window-rules/list-outputs")[0]["workarea"]
    try:
        for title in ("Target", "Source"):
            proc = ctx.Process(target=client, args=(display, title, messages))
            proc.start()
            clients.append(proc)
            window = wait_for(lambda: view(title), title)
            call(control, "wm-actions/set-maximized", id=window["id"], state=True)
            wait_for(lambda: view(title)["bbox"] == workarea, "maximized " + title)

        for minimized in (False, True):
            target = view("Target")
            if minimized:
                call(control, "wm-actions/set-minimized", id=target["id"], state=True)
                time.sleep(.35)
            call(control, "window-rules/focus-view", id=view("Source")["id"])
            wait_for(lambda: view("Source")["activated"], "source focus")
            move(200, 300)
            time.sleep(.06)
            call(control, "stipc/feed_button", combo="BTN_LEFT", mode="press")
            time.sleep(.06)
            move(260, 300)
            assert messages.get(timeout=3) == "begin"
            # Park outside both thumbnails until the opening motion settles.
            move(10, 10)
            for key, state in (("LEFTMETA", True), ("TAB", True), ("TAB", False), ("LEFTMETA", False)):
                call(control, "stipc/feed_key", key="KEY_" + key, state=state)
            time.sleep(.4)
            preview = view("Target")
            assert preview["minimized"] == minimized
            box = preview["bbox"]
            full = workarea["width"]
            assert box["width"] < full

            with connect(path) as events:
                call(events, WATCH, events=["view-minimized", "plugin-activation-state-changed"])
                move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
                changes = []
                while True:
                    event = receive(events)
                    if event["event"] == "view-minimized":
                        changes.append((event["view"]["id"], event["view"]["minimized"]))
                    elif event["plugin"] == "scale" and not event["state"]:
                        break
                # The target must already be restored when Scale hands back input.
                expected = [(target["id"], False)] if minimized else []
                assert changes == expected, (changes, expected)

            # A simultaneous restore zoom shrinks the thumbnail and can send
            # a spurious drag leave/enter pair under the stationary pointer.
            widths = [box["width"]]
            until = time.monotonic() + .4
            while time.monotonic() < until:
                current = view("Target")
                widths.append(current["bbox"]["width"])
                time.sleep(.005)
            assert any(box["width"] + 1 < width < full - 1 for width in widths), widths
            assert all(b >= a - 1 for a, b in zip(widths, widths[1:])), widths
            assert abs(widths[-1] - full) < 1 and current["activated"] and not current["minimized"]
            call(control, "stipc/feed_button", combo="BTN_LEFT", mode="release")
            # GTK sends one leave immediately before delivering the drop.
            assert messages.get(timeout=3) == "leave"
            assert messages.get(timeout=3) == [LINK]
            print("PASS held link drag through Super+Tab, minimized =", minimized)
    finally:
        for proc in clients:
            proc.terminate()
            proc.join(timeout=4)


if __name__ == "__main__":
    with wayfire_session(extra_plugins="grid wm-actions animate scale", extra_config=CONFIG) as session:
        _, display, control, path = session
        exercise(display, control, path)
