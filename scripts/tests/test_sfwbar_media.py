#!/usr/bin/env python3
"""Run via scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_media.py /usr/bin/sfwbar."""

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


def fake_player(runtime):
    from gi.repository import Gio, GLib

    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    iface = "org.mpris.MediaPlayer2.Player"
    path = "/org/mpris/MediaPlayer2"
    xml = f"""<node><interface name="{iface}">
      <method name="PlayPause"/>
      <property name="PlaybackStatus" type="s" access="read"/>
      <property name="Metadata" type="a{{sv}}" access="read"/>
    </interface></node>"""
    props = {
        "PlaybackStatus": GLib.Variant("s", "Playing"),
        "Metadata": GLib.Variant("a{sv}", {
            "xesam:title": GLib.Variant("s", "Midnight City"),
            "xesam:artist": GLib.Variant("as", ["M83"]),
        }),
    }

    def invoke(bus, sender, path, iface, method, args, invocation):
        (runtime / "called").write_text(method)
        props["PlaybackStatus"] = GLib.Variant("s", "Paused")
        bus.emit_signal(None, path, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                        GLib.Variant("(sa{sv}as)", (iface, props, [])))
        invocation.return_value(None)

    bus.register_object(path, Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0], invoke,
                        lambda *args: props[args[-1]], None)
    Gio.bus_own_name_on_connection(bus, "org.mpris.MediaPlayer2.firefox.instance_1",
                                   Gio.BusNameOwnerFlags.NONE, None, None)
    GLib.MainLoop().run()


def exercise(binary, runtime, display, control, path):
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = Path(__file__).resolve().parents[2] / "configs/skel/.config"
    for folder in ("kanso", "gtk-3.0", "sfwbar"):
        shutil.copytree(skel / folder, config / folder, dirs_exist_ok=True)
    (Path.home() / ".config").symlink_to(config)
    # Record the requested source without starting an audio daemon.
    mixer = runtime / "kanso-volume"
    mixer.write_text('#!/usr/bin/env bash\nset -euo pipefail\nprintf "%s\\n" "$@" > "$XDG_RUNTIME_DIR/mixer"\n')
    mixer.chmod(0o700)
    libdir = binary.parent.parent / "lib/sfwbar"
    if (binary.parent / "libsfwbar.so").exists():
        libdir = binary.parent
    env = dict(os.environ, WAYLAND_DISPLAY=display, WAYFIRE_SOCKET=str(path),
               GIO_USE_VFS="local", LD_LIBRARY_PATH=str(libdir),
               PATH=f"{runtime}:{os.environ['PATH']}")
    trigger = runtime / "kanso-media-last-player"

    def view(name):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["app-id"] == name and v["mapped"] and v["geometry"]["width"] > 0), None)

    def card():
        return view("sfwbar-volume-osd")

    def click(x, y):
        call(control, "stipc/move_cursor", x=int(x), y=int(y))
        time.sleep(0.1)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")

    def press():
        trigger.write_text("firefox.instance_1\n")

    player = subprocess.Popen([sys.executable, __file__, "--player"])
    try:
        wait_for(lambda: "firefox.instance_1" in subprocess.run(
            ["playerctl", "-l"], capture_output=True, text=True).stdout, "test player")
        for mode, prefs in [("widget", ""), ("shared", "widget=false"), ("click", "click_only=true")]:
            (config / "sfwbar/media.ini").write_text(f"[media]\n{prefs}\n")
            proc = subprocess.Popen([binary, "-f", config / "sfwbar/sfwbar.config"], env=env)
            try:
                bar = wait_for(lambda: view("sfwbar"), "taskbar")
                time.sleep(0.5)
                assert not card(), "startup should stay silent"
                press()
                if mode == "click":
                    time.sleep(0.35)
                    assert not card(), "click-only mode opened on keypress"
                    click(widget_x, bar["y"] + bar["height"] / 2)
                rect = wait_for(card, mode)
                right = rect["x"] + rect["width"]
                middle = rect["y"] + rect["height"] / 2
                if mode == "widget":
                    widget_x = rect["x"] + rect["width"] / 2
                    click(right - 30, middle)
                    wait_for((runtime / "called").exists, "round PlayPause button")
                    assert (runtime / "called").read_text() == "PlayPause"
                elif mode == "shared":
                    assert rect["x"] + rect["width"] / 2 > widget_x
                    click(right - 92, middle)
                    wait_for((runtime / "mixer").exists, "mixer")
                    assert (runtime / "mixer").read_text().splitlines() == [
                        "show", "--player=Firefox", "--track=Midnight City"]
                else:
                    player.terminate()
                    player.wait(timeout=3)
                    wait_for(lambda: not card(), "player exit")
                assert proc.poll() is None
                print(f"PASS Now Playing {mode}")
            finally:
                proc.terminate()
                proc.wait(timeout=4)
                wait_for(lambda: not view("sfwbar"), "taskbar exit")
    finally:
        if player.poll() is None:
            player.terminate()
            player.wait(timeout=3)


if __name__ == "__main__":
    if sys.argv[1:] == ["--player"]:
        runtime = Path(os.environ["XDG_RUNTIME_DIR"])
        if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
            raise RuntimeError("run inside scripts/run-isolated-session.py")
        fake_player(runtime)
    else:
        run_session(exercise)
