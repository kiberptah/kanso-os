#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_launcher_drop.py /usr/bin/sfwbar"""

import json
from multiprocessing import get_context
import os
from pathlib import Path
import subprocess
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import call, run_session, wait_for


def source(display, runtime, messages):
    os.environ.update(WAYLAND_DISPLAY=display, GDK_BACKEND="wayland", GIO_USE_VFS="local")
    import gi
    gi.require_versions({"Gtk": "3.0", "Gdk": "3.0"})
    from gi.repository import Gdk, GLib, Gtk

    window = Gtk.Window(title="File source")
    area = Gtk.DrawingArea()
    window.add(area)
    window.set_default_size(480, 280)
    area.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, [Gtk.TargetEntry.new("text/uri-list", 0, 0)],
                         Gdk.DragAction.COPY | Gdk.DragAction.MOVE)

    def started():
        window.get_display().sync()
        messages.put("begin")

    def send(widget, context, selection, info, timestamp):
        selection.set_uris(json.loads((runtime / "uris").read_text()))

    area.connect("drag-begin", lambda *_: GLib.idle_add(started))
    area.connect("drag-data-get", send)
    area.connect("drag-data-delete", lambda *_: messages.put("delete"))
    area.connect("drag-end", lambda *_: messages.put("end"))
    window.show_all()
    Gtk.main()


START_BAR = """#Api2
bar {
  edge = "bottom"
  layer = "top"
  button {
    style = "start_btn"
    value = "view-app-grid-symbolic"
    action[LeftClick] = Exec("kanso-launcher toggle")
  }
  label { css = "* { -GtkWidget-hexpand: true; }" }
}
#CSS
window { min-height: 48px; }
button#start_btn { min-height: 44px; min-width: 48px; margin: 2px; }
"""


def exercise(binary, runtime, display, control, path):
    bar = runtime / "bar.config"
    bar.write_text(START_BAR)
    log = runtime / "requests"
    log.touch()
    launcher = runtime / "kanso-launcher"
    launcher.write_text("""#!/usr/bin/python3
import json, os, sys
with open(os.environ['XDG_RUNTIME_DIR'] + '/requests', 'a') as log:
    print(json.dumps(sys.argv[1:]), file=log)
""")
    launcher.chmod(0o700)
    tool = runtime / "A tool $HOME; '100%'"
    tool.write_text('#!/bin/sh\ntouch "$XDG_RUNTIME_DIR/ran"\n')
    tool.chmod(0o700)
    desktop = runtime / "app.Desktop"
    desktop.symlink_to(tool)
    control_name = runtime / "control\nname"
    control_name.symlink_to(tool)
    env = dict(os.environ, WAYLAND_DISPLAY=display, PATH=f"{runtime}:{os.environ['PATH']}",
               LD_LIBRARY_PATH=str(binary.parent.parent / "lib/sfwbar"), GIO_USE_VFS="local")
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)
    ctx = get_context("spawn")
    messages = ctx.Queue()
    panel = subprocess.Popen([binary, "-f", bar], env=env)
    app = ctx.Process(target=source, args=(display, runtime, messages))
    app.start()

    def requests():
        return [json.loads(line) for line in log.read_text().splitlines()]

    def geometry(field, name):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v[field] == name and v["geometry"]["width"] > 0), None)

    def move(x, y):
        call(control, "stipc/move_cursor", x=x, y=y)

    def drag(uris, *, hold=0.08, leave=False, hover=False):
        (runtime / "uris").write_text(json.dumps(uris))
        box = geometry("title", "File source")
        move(box["x"] + 90, box["y"] + 100)
        time.sleep(.08)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="press")
        time.sleep(.05)
        move(box["x"] + 150, box["y"] + 100)
        assert messages.get(timeout=3) == "begin"
        move(x, y)
        time.sleep(hold)
        if hover:
            assert requests() == [["show"]], "hover should open Start without adding the file"
        if leave:
            move(300, 300)
            time.sleep(.6)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="release")
        assert messages.get(timeout=3) == "end", "source must never be asked to delete a file"

    try:
        taskbar = wait_for(lambda: geometry("app-id", "sfwbar"), "taskbar")
        wait_for(lambda: geometry("title", "File source"), "source")
        x, y = taskbar["x"] + 25, taskbar["y"] + taskbar["height"] // 2
        time.sleep(.25)
        move(x, y)
        time.sleep(.1)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        wait_for(lambda: requests() == [["toggle"]], "normal Start click")
        log.write_text("")
        uri = tool.as_uri()
        drag([uri], leave=True)
        assert requests() == [], requests()
        for invalid in ([uri, uri], [uri.replace("file://", "file://remote")],
                        [runtime.as_uri()], [bar.as_uri()], [desktop.as_uri()], [control_name.as_uri()]):
            drag(invalid, hold=.6)
            assert requests() == [], (invalid, requests())
        print("PASS Start ignores early leave, multiple files, remote hosts, folders, documents and symlinked desktop entries")
        for name in ("Game.desktop", "Draw.AppImage"):
            candidate = runtime / name
            candidate.write_text("fixture")
            drag([candidate.as_uri()])
            wait_for(lambda: requests() == [["--add-executable", str(candidate)]], name)
            log.write_text("")
        add = ["--add-executable", str(tool)]
        drag([uri])
        wait_for(lambda: requests() == [add], "quick drop confirmation")
        log.write_text("")
        drag([uri], hold=.9, hover=True)
        wait_for(lambda: requests() == [["show"], add], "single hover and confirmation")
        assert tool.is_file() and not (runtime / "ran").exists()
        print("PASS Start opens on hover and hands off the exact path without moving or running it")
    finally:
        panel.terminate()
        panel.wait(timeout=4)
        app.terminate()
        app.join(timeout=4)


if __name__ == "__main__":
    run_session(exercise)
