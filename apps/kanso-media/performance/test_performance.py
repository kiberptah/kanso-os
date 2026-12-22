"""Run with make check. Use real GTK clients on isolated headless Wayfire."""

from contextlib import contextmanager
import math
import os
from pathlib import Path
import subprocess
import sys
import time

from scripts.tests.test_sfwbar_wayfire_session import call, wait_for, wayfire_session


def client(title, interval):
    if os.environ.get("KANSO_ISOLATED_SESSION") != os.environ["XDG_RUNTIME_DIR"]:
        raise RuntimeError("run inside scripts/run-isolated-session.py")
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("GtkLayerShell", "0.1")
    from gi.repository import GLib, Gtk, GtkLayerShell

    window = Gtk.Window(title=title)
    window.set_decorated(False)
    window.set_default_size(180, 100)
    window.add(Gtk.Label(label=title))
    if title == "media":
        GtkLayerShell.init_for_window(window)
        GtkLayerShell.set_namespace(window, "kanso-media")
        GtkLayerShell.set_layer(window, GtkLayerShell.Layer.OVERLAY)
        GtkLayerShell.set_keyboard_mode(window, GtkLayerShell.KeyboardMode.EXCLUSIVE)
    # A frame callback alone must never be counted as a new buffer.
    if not interval:
        window.add_tick_callback(lambda *_: True)
    if interval:
        GLib.timeout_add(interval, lambda: window.queue_draw() or True)
    window.show_all()
    Gtk.main()


@contextmanager
def running(title, interval):
    proc = subprocess.Popen([sys.executable, __file__, title, str(interval)])
    try:
        yield
    finally:
        proc.terminate()
        proc.wait(timeout=3)


def exercise(control):
    def sample():
        return call(control, "kanso-media/performance")

    def focused(title):
        def current():
            view = call(control, "window-rules/get-focused-view")["info"]
            if view and (view["title"] == title or view["app-id"] == title):
                return view["id"]
        return wait_for(current, f"focus on {title}")

    def rate(view, expected):
        time.sleep(0.5)

        def measured():
            data = sample()
            assert data["view-id"] == view, data
            if expected * 0.8 < data.get("fps", 0) < expected * 1.2:
                assert math.isclose(data["ms"] * data["fps"], 1000), data
                return data
        print(wait_for(measured, f"{expected} FPS"))

    assert sample() == {"result": "ok"}
    with running("first", 40):
        first = focused("first")
        rate(first, 25)
        with running("idle", 0):
            idle = focused("idle")
            time.sleep(1.1)
            assert sample() == {"result": "ok", "view-id": idle}
            with running("second", 100):
                second = focused("second")
                rate(second, 10)
                call(control, "window-rules/focus-view", id=first)
                assert focused("first") == first
                rate(first, 25)
                call(control, "window-rules/focus-view", id=second)
                assert focused("second") == second
                rate(second, 10)
        assert focused("first") == first
        rate(first, 25)
        # Continuous draws while sampling is disabled must leave no backlog.
        time.sleep(3.3)
        with running("media", 20):
            focused("kanso-media")
            assert sample() == {"result": "ok", "view-id": first}
            rate(first, 25)
        assert focused("first") == first
        # Ensure plugin unloading removes the IPC method and all listeners,
        # even while the tracked client continues submitting buffers.
        plugins = call(control, "wayfire/get-config-option", option="core/plugins")["value"]
        disabled = plugins.replace("kanso-media-performance", "")
        for value, enabled in [(disabled, False), (plugins, True)]:
            call(control, "wayfire/set-config-options", **{"core/plugins": value})
            wait_for(lambda: ("kanso-media/performance" in call(control, "list-methods")["methods"])
                     == enabled, "plugin reload")
            time.sleep(0.1)
        assert sample() == {"result": "ok", "view-id": first}
        rate(first, 25)
    wait_for(lambda: sample() == {"result": "ok"}, "last surface detached")


if __name__ == "__main__":
    if len(sys.argv) == 3:
        client(sys.argv[1], int(sys.argv[2]))
    else:
        os.environ["WAYFIRE_PLUGIN_PATH"] = str(Path(__file__).resolve().parent)
        with wayfire_session(extra_plugins="kanso-media-performance") as (_, display, control, _):
            os.environ.update(WAYLAND_DISPLAY=display, GDK_BACKEND="wayland", GIO_USE_VFS="local")
            exercise(control)
        print("PASS buffer rates, idle callbacks, focus, closure, timeout, media overlay and plugin reload")
