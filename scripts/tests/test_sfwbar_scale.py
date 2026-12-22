#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_scale.py /usr/bin/sfwbar"""

import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import time

if __package__:
    from .test_sfwbar_wayfire_session import WATCH, call, connect, receive, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import WATCH, call, connect, receive, run_session, wait_for


def exercise(binary, runtime, display, control, path):
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = Path(__file__).resolve().parents[2] / "configs/skel/.config"
    for folder in ("kanso", "gtk-3.0", "sfwbar"):
        shutil.copytree(skel / folder, config / folder, dirs_exist_ok=True)
    (Path.home() / ".config").symlink_to(config)
    # Keep the production taskbar and styles, with no other buttons or pins.
    bar = config / "sfwbar/sfwbar.config"
    source = bar.read_text()
    bar.write_text(source[:source.index('module("pulsectl")')] +
                   source[source.index("bar {"):source.index("  # Start / App")] +
                   source[source.index("  taskbar {"):source.index("  # Flexible spacer")] +
                   '  label { css = "* { -GtkWidget-hexpand: true; }" }\n}\n' +
                   source[source.index("#CSS"):])
    env = dict(os.environ, WAYLAND_DISPLAY=display,
               GIO_USE_VFS="local", LD_LIBRARY_PATH=str(binary.parent.parent / "lib/sfwbar"))
    # Match kanso-sfwbar.service. WAYFIRE_SOCKET selects a different backend.
    env.pop("WAYFIRE_SOCKET", None)
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)
    children = []

    def views():
        return [v for v in call(control, "window-rules/list-views") if v["mapped"]]

    def view(app):
        return next((v for v in views() if v["app-id"] == app), None)

    def active():
        return call(control, "window-rules/list-outputs")[0]["scale-active"]

    def move(x, y):
        call(control, "stipc/move_cursor", x=int(x), y=int(y))

    def click():
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")

    def overview():
        move(10, 10)
        call(control, "scale/toggle")
        wait_for(active, "Super+Tab")
        time.sleep(0.4)

    def launch(app, title):
        children.append(subprocess.Popen(
            ["foot", "--app-id", app, "--title", title, "sleep", "90"], env=env))
        wait_for(lambda: any(v["title"] == title for v in views()), title)
        time.sleep(0.25)

    def selected(app):
        v = view(app)
        return not active() and v["activated"] and not v["minimized"]

    def start_bar():
        process = subprocess.Popen([binary, "-f", bar], env=env)
        children.append(process)
        health = runtime / "kanso-sfwbar-wayfire.json"

        def ready():
            if health.exists():
                status = json.loads(health.read_text())
                return status["pid"] == process.pid and status["state"] == "ready"
            return False

        wait_for(ready, "taskbar IPC synchronization")
        rect = wait_for(lambda: view("sfwbar"), "taskbar")["geometry"]
        return rect["y"] + rect["height"] // 2

    try:
        y = start_bar()
        launch("foot", "Single")
        overview()
        with connect(path) as events:
            call(events, WATCH, events=["view-minimized"])
            move(26, y)
            time.sleep(0.1)
            click()
            wait_for(lambda: selected("foot"), "focused window selection")
            time.sleep(0.4)
            assert not select.select([events], [], [], 0)[0], receive(events)
        print("PASS focused window selected without minimizing")
        click()
        wait_for(lambda: view("foot")["minimized"], "normal taskbar minimize")
        time.sleep(0.4)
        overview()
        # A new taskbar must pick up an already active overview from the
        # output snapshot, even though it missed the activation event.
        children[0].terminate()
        children[0].wait(timeout=4)
        wait_for(lambda: not view("sfwbar"), "old taskbar exit")
        y = start_bar()
        time.sleep(0.4)
        width = view("foot")["bbox"]["width"]
        move(26, y)
        time.sleep(0.1)
        click()
        wait_for(lambda: selected("foot"), "minimized window selection")
        # A concurrent restore animation would shrink the thumbnail to the panel.
        for _ in range(20):
            assert view("foot")["bbox"]["width"] >= width - 2
            time.sleep(0.02)
        print("PASS normal minimize and Super+Tab restore")
        launch("firefox", "Group A")
        launch("firefox", "Group B")
        overview()
        move(80, y)
        time.sleep(0.1)
        click()
        wait_for(lambda: view("sfwbar-preview"), "group previews")
        time.sleep(0.3)
        click()
        wait_for(lambda: not view("sfwbar-preview"), "group collapse")
        assert active()
        click()
        group = wait_for(lambda: view("sfwbar-preview"), "group reopen")["geometry"]
        time.sleep(0.35)
        move(group["x"] + group["width"] // 4, group["y"] + group["height"] // 2)
        time.sleep(0.8)
        assert active(), "preview hover activated a window"
        click()
        wait_for(lambda: not active() and any(v["title"] == "Group A" and v["activated"]
                                             for v in views()), "first preview selection")
        time.sleep(0.4)
        print("PASS group toggle, hover and preview selection")
        overview()
        move(26, y)
        single = wait_for(lambda: view("sfwbar-preview"), "single preview")["geometry"]
        time.sleep(0.35)
        move(single["x"] + single["width"] // 2, single["y"] + single["height"] // 2)
        time.sleep(0.8)
        assert active() and not view("foot")["activated"]
        click()
        wait_for(lambda: selected("foot"), "single preview selection")
        time.sleep(0.4)
        overview()
        box = view("firefox")["bbox"]
        move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
        time.sleep(0.1)
        click()
        wait_for(lambda: selected("firefox"), "mosaic window selection")
        print("PASS single preview and mosaic window selection")
    finally:
        for child in children:
            child.terminate()
        for child in children:
            child.wait(timeout=4)


if __name__ == "__main__":
    run_session(exercise, extra_plugins="scale ext-toplevel wm-actions animate",
                extra_config="[scale]\ninclude_minimized = true\ntitle_overlay = mouse\nduration = 240ms\n"
                             "[animate]\nminimize_animation = zoom\n")
