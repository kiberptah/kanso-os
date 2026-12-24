#!/usr/bin/env python3
"""Run via scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_media.py /usr/bin/sfwbar."""

import json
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


def fake_player(runtime, name):
    from gi.repository import Gio, GLib

    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    iface = "org.mpris.MediaPlayer2.Player"
    path = "/org/mpris/MediaPlayer2"
    xml = f"""<node><interface name="{iface}">
      <method name="PlayPause"/>
      <method name="Play"/>
      <method name="Pause"/>
      <property name="CanControl" type="b" access="read"/>
      <property name="CanPlay" type="b" access="read"/>
      <property name="CanPause" type="b" access="read"/>
      <property name="PlaybackStatus" type="s" access="read"/>
      <property name="Metadata" type="a{{sv}}" access="read"/>
    </interface></node>"""
    title = "Midnight City" if name == "firefox.instance_1" else f"Track from {name}"
    props = {
        "CanControl": GLib.Variant("b", True),
        "CanPlay": GLib.Variant("b", True),
        "CanPause": GLib.Variant("b", True),
        "PlaybackStatus": GLib.Variant("s", "Playing"),
        "Metadata": GLib.Variant("a{sv}", {
            "mpris:trackid": GLib.Variant("o", "/track/1"),
            "xesam:title": GLib.Variant("s", title),
            "xesam:artist": GLib.Variant("as", ["M83"]),
        }),
    }

    def invoke(bus, sender, path, iface, method, args, invocation):
        (runtime / f"called-{name}").write_text(method)
        if method == "Play" and (runtime / f"ignore-play-{name}").exists():
            invocation.return_value(None)
            return
        playing = props["PlaybackStatus"].unpack() == "Playing"
        pause = method == "Pause" or (method == "PlayPause" and playing)
        props["PlaybackStatus"] = GLib.Variant("s", "Paused" if pause else "Playing")
        bus.emit_signal(None, path, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                        GLib.Variant("(sa{sv}as)", (iface, props, [])))
        invocation.return_value(None)

    bus.register_object(path, Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0], invoke,
                        lambda *args: props[args[-1]], None)
    Gio.bus_own_name_on_connection(bus, f"org.mpris.MediaPlayer2.{name}",
                                   Gio.BusNameOwnerFlags.NONE, None, None)
    GLib.MainLoop().run()


def exercise(binary, runtime, display, control, path):
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = Path(__file__).resolve().parents[2] / "configs/skel/.config"
    for folder in ("kanso", "gtk-3.0", "sfwbar"):
        shutil.copytree(skel / folder, config / folder, dirs_exist_ok=True)
    (Path.home() / ".config").symlink_to(config)
    libdir = binary.parent.parent / "lib/sfwbar"
    if (binary.parent / "libsfwbar.so").exists():
        libdir = binary.parent
    env = dict(os.environ, WAYLAND_DISPLAY=display, WAYFIRE_SOCKET=str(path),
               GIO_USE_VFS="local", LD_LIBRARY_PATH=str(libdir))
    trigger = runtime / "kanso-media-last-player"

    def view(name):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["app-id"] == name and v["mapped"] and v["geometry"]["width"] > 0), None)

    def card():
        return view("kanso-extruded-flyout")

    def volume():
        return view("sfwbar-volume-osd")

    def move(x, y):
        call(control, "stipc/move_cursor", x=int(x), y=int(y))

    def click(x, y):
        move(x, y)
        time.sleep(0.1)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")

    def pixels(rect):
        geometry = "{x},{y} {width}x{height}".format(**rect)
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-g", geometry, "-"], env=env, timeout=3)
        data = ppm.split(b"\n", 3)[-1]
        assert len(data) == rect["width"] * rect["height"] * 3
        return data

    def check_retraction(rect):
        rect = {key: int(value) for key, value in rect.items()}
        # On the default bottom taskbar, the far side clears first. A fade
        # changes the entire card at once and an immediate hide skips this frame.
        frames = []
        while card() and len(frames) < 10:
            frames.append(pixels(rect))
        wait_for(lambda: not card(), "retraction complete")
        background = pixels(rect)
        strip = rect["width"] * 3 * (rect["height"] // 5)
        assert any(frame[:strip] == background[:strip] and frame[-strip:] != background[-strip:]
                   for frame in frames), "no partial slide back to the taskbar"

    def levels():
        inputs = json.loads(subprocess.check_output(["pactl", "-f", "json", "list", "sink-inputs"]))
        return {i["properties"]["application.name"]: i["volume"]["front-left"]["value"]
                for i in inputs if i["properties"].get("application.name") in ("Firefox", "Other")}

    def master():
        return subprocess.check_output(["pactl", "get-sink-volume", "@DEFAULT_SINK@"])

    def compact_volume():
        (runtime / "kanso-volume-osd.trigger").write_text("1")
        pill = wait_for(volume, "compact volume")
        assert pill["width"] < 100 and pill["height"] < 100 and not card(), pill
        return pill["width"], pill["height"]

    def hardware_keys():
        helper = Path(__file__).resolve().parents[2] / "configs/bin/kanso-media-key"
        # Two sessions report Playing. Firefox is the last target but muted.
        firefox = "firefox.instance_1"
        name = "other.instance_3"
        inputs = json.loads(subprocess.check_output(["pactl", "-f", "json", "list", "sink-inputs"]))
        stream = next(str(i["index"]) for i in inputs if i["properties"].get("application.name") == "Firefox")
        extra = subprocess.Popen([sys.executable, __file__, "--player", name])
        try:
            wait_for(lambda: name in subprocess.run(
                ["playerctl", "-l"], capture_output=True, text=True).stdout, "second player")
            subprocess.run(["pactl", "set-sink-input-mute", stream, "1"], check=True)
            subprocess.run(["playerctl", "-p", firefox, "play"], check=True)
            for target, method in [(name, "Pause"), (firefox, "Pause"), (firefox, "Play")]:
                subprocess.run([helper, "play-pause"], check=True, timeout=4)
                assert trigger.read_text().strip() == target
                assert (runtime / f"called-{target}").read_text() == method
                wait_for(card, "key preview after player selection")
                wait_for(lambda: not card(), "key preview expired")
            print("PASS hardware keys pause audible first, pause remaining and resume last")

            def press():
                subprocess.run([helper, "play-pause"], check=True, timeout=4)

            def state(player):
                return subprocess.check_output(["playerctl", "-p", player, "status"], text=True).strip()

            press()
            assert state(firefox) == state(name) == "Paused"
            ignore = runtime / f"ignore-play-{firefox}"
            ignore.touch()
            press()
            assert (runtime / f"called-{firefox}").read_text() == "Play"
            assert state(firefox) == state(name) == "Paused"
            press()
            assert state(firefox) == "Paused" and state(name) == "Playing"
            assert trigger.read_text().strip() == name
            ignore.unlink()

            press()
            ignore = runtime / f"ignore-play-{name}"
            ignore.touch()
            press()
            ignore.unlink()
            subprocess.run(["playerctl", "-p", name, "play"], check=True)
            press()
            assert state(firefox) == state(name) == "Paused"
            assert (runtime / f"called-{name}").read_text() == "Pause"
            wait_for(lambda: not card(), "recovery preview expired")
            print("PASS hardware keys recover from ignored and delayed resume")
        finally:
            extra.terminate()
            extra.wait(timeout=3)
            subprocess.run(["playerctl", "-p", firefox, "pause"], check=True)
            subprocess.run(["pactl", "set-sink-input-mute", stream, "0"], check=True)

    def multiple_players(single):
        extras = []

        def add(name):
            extras.append(subprocess.Popen([sys.executable, __file__, "--player", name]))

        def remove():
            proc = extras.pop()
            proc.terminate()
            proc.wait(timeout=3)

        def taller(previous):
            rect = card()
            return rect if rect and rect["height"] > previous["height"] else None

        try:
            # A player can keep its playback controls while its stream comes
            # and goes. Measure both layouts before exercising mixed scrolling.
            add("fourth")
            compact = wait_for(lambda: taller(single), "player without a stream")
            stream = subprocess.Popen(["pacat", "--playback", "--client-name=Fourth", "/dev/zero"])
            try:
                two = wait_for(lambda: taller(compact), "show newly writable volume")
                assert two["width"] == compact["width"] == single["width"]
            finally:
                stream.terminate()
                stream.wait(timeout=3)
            wait_for(lambda: card() == compact, "collapse missing volume")
            remove()
            wait_for(lambda: card() == single, "remove compact row")

            add("other")
            wait_for(lambda: card() == two, "two player rows with sliders")
            step = two["height"] - single["height"]
            right = two["x"] + two["width"]
            before, sink = levels(), master()
            click(two["x"] + two["width"] / 2, two["y"] + two["height"] - 25)
            wait_for(lambda: levels()["Other"] < before["Other"], "second player's slider")
            assert levels()["Firefox"] == before["Firefox"] and master() == sink
            click(right - 30, two["y"] + step + 32)
            wait_for((runtime / "called-other").exists, "second player's PlayPause")
            assert card() == two, "pause should keep both players available"

            add("firefox.instance_2")
            three = dict(two, y=two["y"] - step, height=two["height"] + step)
            wait_for(lambda: card() == three, "third player row with shared volume")
            # The second Firefox session shares app volume, but its playback
            # command must reach its own MPRIS service even after reordering.
            before = levels()
            click(three["x"] + 120, three["y"] + three["height"] - 25)
            wait_for(lambda: levels()["Firefox"] < before["Firefox"], "shared Firefox volume")
            assert levels()["Other"] == before["Other"] and master() == sink
            add("fourth")
            time.sleep(0.5)
            assert card() == three, "fourth player should scroll"
            bottom = three["y"] + three["height"]
            click(right - 19, bottom - 20)
            time.sleep(0.3)
            click(right - 44, bottom - 35)
            wait_for((runtime / "called-fourth").exists, "scrolled fourth player's PlayPause")
            click(widget_x, y)
            wait_for(lambda: not card(), "close scrolled list")
            click(widget_x, y)
            # Playing Firefox sorts first. The compact fourth player now
            # precedes Other, so exactly two sliders fit in the first three rows.
            mixed = dict(compact, y=compact["y"] - step, height=compact["height"] + step)
            wait_for(lambda: card() == mixed, "reopen three mixed-height rows")
            click(right - 44, mixed["y"] + 32)
            wait_for((runtime / "called-firefox.instance_2").exists, "playing session first")
            remove()
            remove()
            wait_for(lambda: card() == two, "shrink back to two players")
            remove()
            wait_for(lambda: card() == single, "restore compact player")
            print("PASS multiple players, independent controls and scrolling")
        finally:
            while extras:
                remove()

    def closed_firefox_tab():
        import gi
        gi.require_version("Gst", "1.0")
        from gi.repository import Gst

        Gst.init(None)
        firefox_stream.terminate()
        firefox_stream.wait(timeout=3)
        wait_for(lambda: "Firefox" not in levels(), "remove running Firefox stream")
        pipeline = Gst.parse_launch(
            'audiotestsrc wave=silence ! audioconvert ! pulsesink client-name=Firefox '
            'stream-properties="props,media.title=(string)OpenTab"')
        try:
            pipeline.set_state(Gst.State.PAUSED)
            def paused_tab():
                streams = json.loads(subprocess.check_output(["pactl", "-f", "json", "list", "sink-inputs"]))
                return any(i["corked"] and i["properties"].get("media.title") == "OpenTab" for i in streams)

            wait_for(paused_tab, "paused Firefox tab")
            subprocess.run(["playerctl", "-p", "firefox.instance_1", "play"], check=True)
            called = runtime / "called-firefox.instance_1"
            called.unlink()
            time.sleep(0.4)
            rect = card()
            click(rect["x"] + rect["width"] - 30, rect["y"] + 32)
            time.sleep(0.4)
            assert not called.exists(), "widget controlled the closed tab"
            pipeline.set_state(Gst.State.PLAYING)
            wait_for(lambda: not paused_tab(), "resume in browser")
            time.sleep(0.4)
            click(rect["x"] + rect["width"] - 30, rect["y"] + 32)
            wait_for(called.exists, "reconnected Firefox control")
            assert called.read_text() == "Pause"
            print("PASS closed Firefox tab and playback recovery")
        finally:
            pipeline.set_state(Gst.State.NULL)

    def stale_player(single):
        # A non-browser player has kept the paused controller for an old track.
        # Clicking its row must send Pause, since PlayPause would start that track.
        name = "music.instance_1"
        called = runtime / f"called-{name}"
        app = subprocess.Popen([sys.executable, __file__, "--player", name])
        stream = subprocess.Popen(["pacat", "--playback", "--client-name=Music",
                                   "--stream-name=New track", "/dev/zero"])
        try:
            wait_for(lambda: name in subprocess.run(
                ["playerctl", "-l"], capture_output=True, text=True).stdout, "music player")
            subprocess.run(["playerctl", "-p", name, "pause"], check=True)
            called.unlink()
            wait_for(lambda: card() and card()["height"] > single["height"], "music row")
            time.sleep(0.4)
            rect = card()
            click(rect["x"] + rect["width"] - 30, rect["y"] + single["height"] + 32)
            wait_for(called.exists, "stale track pause")
            assert called.read_text() == "Pause", called.read_text()
            print("PASS stale non-browser row sends Pause")
        finally:
            for child in (stream, app):
                child.terminate()
                child.wait(timeout=3)
            wait_for(lambda: card() == single, "remove music player")

    # The isolation helper owns the private bus, audio sockets and all descendants.
    subprocess.Popen(["pipewire"])
    wait_for((runtime / "pipewire-0").is_socket, "private PipeWire")
    subprocess.Popen(["pipewire-pulse"])
    subprocess.Popen(["wireplumber"])
    wait_for((runtime / "pulse/native").is_socket, "private PulseAudio")
    subprocess.run(["pactl", "load-module", "module-null-sink", "sink_name=test"], check=True)
    for name in ("Firefox", "Other"):
        stream = subprocess.Popen(["pacat", "--playback", f"--client-name={name}", "/dev/zero"])
        if name == "Firefox":
            firefox_stream = stream
    wait_for(lambda: len(levels()) == 2, "private test streams")
    player = subprocess.Popen([sys.executable, __file__, "--player", "firefox.instance_1"])
    try:
        wait_for(lambda: "firefox.instance_1" in subprocess.run(
            ["playerctl", "-l"], capture_output=True, text=True).stdout, "test player")
        for mode, prefs in [("widget", ""), ("disabled", "widget=false"),
                            ("no hover", "hover=false"), ("click", "click_only=true")]:
            move(20, 20)
            (config / "sfwbar/media.ini").write_text(f"[media]\n{prefs}\n")
            if mode == "click":
                # Wayland GTK reads this through GSettings before settings.ini.
                # Share a private keyfile with the child under the isolated XDG home.
                env["GSETTINGS_BACKEND"] = "keyfile"
                subprocess.run(["gsettings", "set", "org.gnome.desktop.interface",
                                "enable-animations", "false"], env=env, check=True)
            proc = subprocess.Popen([binary, "-f", config / "sfwbar/sfwbar.config"], env=env)
            try:
                bar = wait_for(lambda: view("sfwbar"), "taskbar")
                y = bar["y"] + bar["height"] / 2
                time.sleep(1.5)  # pulsectl connects on its first one-second timer
                assert not card() and not volume(), "startup should stay silent"
                trigger.write_text("firefox.instance_1\n")
                if mode in ("disabled", "click"):
                    time.sleep(0.35)
                    assert not card() and not volume(), mode
                if mode == "disabled":
                    assert compact_volume() == pill_size
                elif mode == "widget":
                    rect = wait_for(card, mode)
                    widget_x = rect["x"] + rect["width"] / 2
                    right = rect["x"] + rect["width"]
                    move(widget_x, y)
                    time.sleep(1.8)
                    assert card(), "media-key timer closed over the button"
                    move(widget_x, rect["y"] + 30)
                    time.sleep(0.5)
                    # The first mapped frame can precede the audio subscription.
                    rect = card()
                    assert rect, "crossing into the panel dismissed it"
                    before, sink = levels(), master()
                    click(widget_x, rect["y"] + rect["height"] - 25)
                    wait_for(lambda: levels()["Firefox"] < before["Firefox"], "app volume change")
                    assert levels()["Other"] == before["Other"] and master() == sink
                    assert not volume(), "app volume must not launch the system OSD"
                    click(right - 30, rect["y"] + 32)
                    wait_for((runtime / "called-firefox.instance_1").exists, "round PlayPause button")
                    assert (runtime / "called-firefox.instance_1").read_text() == "PlayPause"
                    move(20, 20)
                    wait_for(lambda: not card(), "hover exit")
                    move(widget_x, y)
                    wait_for(card, "hover enabled by default")
                    move(20, 20)
                    wait_for(lambda: not card(), "hover close")
                    click(widget_x, y)
                    wait_for(card, "first click")
                    move(20, 20)
                    time.sleep(1.9)
                    assert card(), "click-opened flyout timed out"
                    click(widget_x, y)
                    check_retraction(rect)
                    time.sleep(0.8)
                    assert not card(), "release or hover reopened the flyout"
                    click(widget_x, y)
                    wait_for(card, "next click")
                    time.sleep(0.3)
                    call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
                    wait_for(lambda: not view("kanso-overflow-backdrop"), "release input")
                    assert card(), "hid before completing the slide"
                    call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
                    time.sleep(0.35)
                    assert card() and view("kanso-overflow-backdrop"), "reopen lost to old close"
                    click(20, 20)
                    wait_for(lambda: not card(), "outside press")
                    pill_size = compact_volume()
                else:
                    if mode == "no hover":
                        wait_for(card, "media keys still work with hover off")
                        wait_for(lambda: not card(), "key feedback expired")
                        hardware_keys()
                    move(widget_x, y)
                    time.sleep(0.8)
                    assert not card(), "hover disabled"
                    click(widget_x, y)
                    wait_for(card, "manual open")
                    if mode == "click":
                        time.sleep(0.3)
                        click(widget_x, y)
                        wait_for(lambda: not view("kanso-overflow-backdrop"), "release input")
                        time.sleep(0.035)
                        assert not card(), "reduced motion still animating"
                        click(widget_x, y)
                        wait_for(lambda: card() == rect, "manual reopen with app volume")
                        multiple_players(rect)
                        stale_player(wait_for(card, "single player"))
                        closed_firefox_tab()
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
    if sys.argv[1:2] == ["--player"]:
        runtime = Path(os.environ["XDG_RUNTIME_DIR"])
        if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
            raise RuntimeError("run inside scripts/run-isolated-session.py")
        fake_player(runtime, sys.argv[2])
    else:
        run_session(exercise)
