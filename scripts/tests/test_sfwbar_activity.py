#!/usr/bin/env python3
"""Run under scripts/run-isolated-session.py with sfwbar and kanso-flatpak paths."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, run_session, wait_for
else:
    from test_sfwbar_wayfire_session import call, run_session, wait_for


def exercise(binary, runtime, display, control, path):
    from gi.repository import Gio, GLib

    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = Path(__file__).resolve().parents[2] / "configs/skel/.config"
    for folder in ("kanso", "gtk-3.0", "sfwbar"):
        shutil.copytree(skel / folder, config / folder, dirs_exist_ok=True)
    (Path.home() / ".config").symlink_to(config)
    bar = config / "sfwbar/sfwbar.config"
    source = bar.read_text()
    bar.write_text(source[:source.index('module("pulsectl")')] +
                   source[source.index("bar {"):source.index("  # Start / App")] +
                   source[source.index("  taskbar {"):source.index("  # Flexible spacer")] +
                   '  label { css = "* { -GtkWidget-hexpand: true; }" }\n}\n' +
                   source[source.index("#CSS"):])
    env = dict(os.environ, WAYLAND_DISPLAY=display, GIO_USE_VFS="local",
               LD_LIBRARY_PATH=str(binary.parent.parent / "lib/sfwbar"))
    (runtime / f"wayfire-{display}-.socket").symlink_to(path)
    children = []

    def launch(*args):
        process = subprocess.Popen(args, env=env)
        children.append(process)
        return process

    def view(app):
        return next((v for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app), None)

    def start_bar():
        process = launch(binary, "-f", bar)
        rect = wait_for(lambda: view("sfwbar"), "bar")["geometry"]
        time.sleep(0.6)
        return process, int(rect["y"] + rect["height"] // 2)

    def pixels():
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-g",
                                       f"0,{y - 19} 52x38", "-"], env=env, timeout=3)
        return ppm.split(b"\n", 3)[3]

    def center(frame):
        # The central 8x8 pixels must be clear of the original app artwork.
        return {frame[i:i + 3] for row in range(15, 23)
                for i in range(3 * (52 * row + 22), 3 * (52 * row + 30), 3)}

    def ring_width(frame):
        # Sample across the center, including the dim track on both sides.
        row = frame[19 * 52 * 3:20 * 52 * 3:3]
        ink = [x for x in range(6, 42) if abs(row[x] - row[24]) > 10]
        return max(ink) - min(ink) + 1

    def moving():
        first = pixels()
        time.sleep(0.21)
        return sum(x != y for x, y in zip(first, pixels())) > 120

    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    def send(state, fraction=0.0):
        bus.emit_signal(None, "/org/kanso/Taskbar", "org.kanso.Taskbar1", "Changed",
                        GLib.Variant("(ssd)", ("foot", state, fraction)))
        bus.flush_sync(None)
        time.sleep(0.15)

    try:
        proc, y = start_bar()
        term = launch("foot", "--app-id", "foot", "sleep", "60")
        wait_for(lambda: view("foot"), "foot")
        time.sleep(0.6)
        normal = pixels()
        send("busy")
        assert moving(), "spinner did not move"
        assert len(center(normal)) > 1 and len(center(pixels())) == 1, "artwork behind spinner"
        spinner = ring_width(pixels())
        send("progress", 0.45)
        progress = pixels()
        assert abs(spinner - ring_width(progress)) <= 1, "matching ring diameters"
        assert 22 <= spinner <= 25, "compact spinner diameter"
        assert progress != normal and not moving()
        send("progress", 1.1)
        assert pixels() == progress
        send("success")
        success = pixels()
        send("error")
        assert len({normal, progress, success, pixels()}) == 4
        send("idle")
        assert pixels() == normal
        send("busy")
        bus.close_sync(None)
        wait_for(lambda: pixels() == normal, "restore icon on sender loss")
        print("PASS busy, progress, validation, results, idle and disconnect")
        term.terminate()
        term.wait(timeout=4)
        demo = launch(sys.argv[2], "demo", "--mode", "inspecting")
        wait_for(lambda: view("kanso-flatpak"), "Flatpak inspection")
        time.sleep(0.6)
        assert moving(), "installer activity"
        call(control, "stipc/move_cursor", x=26, y=y)
        time.sleep(0.1)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        call(control, "stipc/move_cursor", x=500, y=200)
        wait_for(lambda: view("kanso-flatpak")["minimized"], "minimize")
        time.sleep(0.4)
        assert moving(), "minimized installer"
        proc.terminate()
        proc.wait(timeout=4)
        proc, y = start_bar()
        assert moving(), "replay after taskbar restart"
        print("PASS real Flatpak spinner, minimized and restarted")
        proc.terminate()
        proc.wait(timeout=4)
        env["GSETTINGS_BACKEND"] = "keyfile"
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface",
                        "enable-animations", "false"], env=env, check=True)
        proc, y = start_bar()
        assert not moving(), "reduced motion"
        demo.terminate()
        demo.wait(timeout=4)
        print("PASS reduced motion")
        wait_for(lambda: not view("kanso-flatpak"), "inspection exit")
        launch(sys.argv[2], "demo", "--mode", "install")
        wait_for(lambda: view("kanso-flatpak"), "install confirmation")
        time.sleep(0.65)
        artwork = pixels()
        for pressed in (True, False):
            call(control, "stipc/feed_key", key="KEY_ENTER", state=pressed)
        time.sleep(0.5)
        assert pixels() != artwork and moving(), "measured progress"
        time.sleep(1.25)
        assert pixels() != artwork and not moving(), "brief completion mark"
        wait_for(lambda: pixels() == artwork, "completion restores the normal icon")
        print("PASS Flatpak demo progress and automatic restoration")
    finally:
        for child in children:
            child.terminate()
        for child in children:
            child.wait(timeout=4)


if __name__ == "__main__":
    run_session(exercise, extra_plugins="wm-actions")
