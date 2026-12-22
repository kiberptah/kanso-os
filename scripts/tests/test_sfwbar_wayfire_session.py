#!/usr/bin/env python3
"""Exercise the actual language widget and a slow Wayfire subscriber in isolation.

scripts/run-isolated-session.py -- python3 scripts/tests/test_sfwbar_wayfire_session.py /usr/bin/sfwbar
"""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time


WATCH = "window-rules/events/watch"
CHANGE = "keyboard-modifier-state-changed"
KEYBOARD = "wayfire/get-keyboard-state"
OK = {"result": "ok"}


def wait_for(predicate, description):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if result := predicate():
            return result
        time.sleep(0.02)
    raise RuntimeError(f"timed out waiting for {description}")


def connect(path):
    stream = socket.socket(socket.AF_UNIX)
    stream.settimeout(4)
    stream.connect(str(path))
    return stream


def frame(message):
    payload = json.dumps(message).encode()
    return struct.pack("<I", len(payload)) + payload


def receive(stream):
    def exact(size):
        data = bytearray()
        while len(data) < size:
            part = stream.recv(size - len(data))
            if not part:
                raise RuntimeError("unexpected disconnect")
            data.extend(part)
        return data

    size, = struct.unpack("<I", exact(4))
    assert 0 < size <= 1 << 20, size
    return json.loads(exact(size))


def call(stream, method, **data):
    stream.sendall(frame({"method": method, "data": data}))
    reply = receive(stream)
    assert "error" not in reply, reply
    return reply


def change(control, index):
    assert call(control, "wayfire/set-keyboard-state", **{"layout-index": index}) == OK


def burst(control, path):
    with connect(path) as subscriber:
        assert call(subscriber, WATCH, events=[CHANGE]) == OK
        # Leave all frames unread while Wayfire services a separate control socket.
        for n in range(3500):
            change(control, (n + 1) % 2)
        for n in range(3500):
            event = receive(subscriber)
            assert event["event"] == CHANGE and event["state"]["layout-index"] == (n + 1) % 2
        change(control, 1)
        assert receive(subscriber)["state"]["layout-index"] == 1
        change(control, 0)
    print("PASS Wayfire sent 3,500 queued events in order and kept the subscription")


def exercise(binary, runtime, display, control, path):
    import fcntl
    import termios

    burst(control, path)

    health = runtime / "kanso-sfwbar-wayfire.json"
    endpoint = runtime / f"wayfire-{display}-.socket"
    log = runtime / "sfwbar.log"
    config = runtime / "bar.config"
    config.write_text("""#Api2
bar {
  edge = "bottom"
  layer = "top"
  widget "language.widget"
}
#CSS
window { min-height: 48px; }
label#language { min-width: 100px; min-height: 48px; }
""")
    env = dict(os.environ, WAYLAND_DISPLAY=display, LD_LIBRARY_PATH=str(binary.parent.parent / "lib/sfwbar"),
               GIO_USE_VFS="local")
    env.pop("WAYFIRE_SOCKET", None)
    with log.open("w") as stderr:
        proc = subprocess.Popen([binary, "-d", "-f", config], env=env, stderr=stderr)

    def state(expected):
        def ready():
            if not health.exists():
                return False
            status = json.loads(health.read_text())
            assert status["pid"] == proc.pid
            return status["state"] == expected
        wait_for(ready, expected)

    def label(expected, start):
        wait_for(lambda: f" = '{expected}', vstate:" in log.read_text()[start:], f"language {expected}")
        return len(log.read_text())

    def accept_watch(listener):
        conn, _ = listener.accept()
        conn.settimeout(4)
        req = receive(conn)
        assert req["method"] == WATCH and CHANGE in req["data"]["events"]
        return conn

    def click_language(*, first=False, button="BTN_LEFT"):
        panel = next(v for v in call(control, "window-rules/list-views") if v["app-id"] == "sfwbar")
        rect = panel["geometry"]
        assert call(control, "stipc/move_cursor", x=rect["x"] + 30, y=rect["y"] + 24) == OK
        if first:
            # The expression can be evaluated before GTK has made the
            # previously hidden label a pointer target. Wait for its tooltip.
            wait_for(lambda: "Keyboard Layout: English (US)" in log.read_text(), "language hover")
        assert call(control, "stipc/feed_button", combo=button, mode="full") == OK

    def send_keyboard(conn, keyboard):
        conn.sendall(frame({"event": CHANGE, "state": keyboard}))
        # Wait until GTK has read the event before releasing a competing
        # command reply. A modifier alone does not change the label.
        wait_for(lambda: fcntl.ioctl(conn, termios.TIOCOUTQ, bytes(4)) == bytes(4),
                 "keyboard event delivery")

    def read_only(listener, keyboard):
        query, _ = listener.accept()
        with query:
            query.settimeout(4)
            assert receive(query)["method"] == KEYBOARD
            query.sendall(frame(keyboard))
            assert query.recv(1) == b"", "a read-only refresh replayed the switch"

    def check_popup(listener, conn, us, ru, start):
        click_language(button="BTN_RIGHT")
        # The menu opened with US and Russian. Refresh the list, lose the
        # keyboard, then get a different list while the popup stays open.
        read_only(listener, {**ru, "possible-layouts": [*us["possible-layouts"], "German"]})
        start = label("RU", start)
        send_keyboard(conn, {"layout": "unknown", "possible-layouts": []})
        changed = {**us, "layout-index": 1, "possible-layouts": ["German", us["layout"]]}
        send_keyboard(conn, changed)
        start = label("US", start)
        for key in ("KEY_HOME", "KEY_ENTER"):
            for pressed in (True, False):
                assert call(control, "stipc/feed_key", key=key, state=pressed) == OK
        select, _ = listener.accept()
        with select:
            select.settimeout(4)
            assert receive(select)["method"] == KEYBOARD
            select.sendall(frame(changed))
            assert receive(select) == {"method": "wayfire/set-keyboard-state",
                                       "data": {"layout-index": 0}}
            select.sendall(frame(OK))
            assert receive(select)["method"] == KEYBOARD
            select.sendall(frame({**changed, "layout-index": 0, "layout": "German"}))
        start = label("DE", start)
        send_keyboard(conn, us)
        print("PASS open language menu followed layout changes and keyboard removal")
        return label("US", start)

    try:
        # Start without a socket. Reject one watch, stall another, and send
        # a malformed snapshot. None of these should become a healthy watch.
        state("disconnected")
        with socket.socket(socket.AF_UNIX) as listener:
            listener.settimeout(5)
            listener.bind(str(endpoint))
            listener.listen()
            with accept_watch(listener) as conn:
                conn.sendall(frame({"error": "unavailable"}))
                assert conn.recv(1) == b""
            with accept_watch(listener) as conn:
                state("connecting")
                assert conn.recv(1) == b""
            with accept_watch(listener) as conn:
                conn.sendall(frame(OK))
                assert receive(conn)["method"] == "window-rules/list-outputs"
                state("syncing")
                conn.sendall(frame({"error": "no outputs"}))
                assert conn.recv(1) == b""

            with accept_watch(listener) as conn:
                # The event precedes the authoritative keyboard snapshot. A
                # later event at the end of the stream must still take effect.
                conn.sendall(frame(OK))
                seen = set()
                while True:
                    method = receive(conn)["method"]
                    assert method not in seen, method
                    seen.add(method)
                    reply = call(control, method)
                    if method == KEYBOARD:
                        state("syncing")
                        event = {"event": CHANGE, "state": {**reply, "layout-index": 1,
                                                            "layout": reply["possible-layouts"][1]}}
                        conn.sendall(frame(event) + frame(reply))
                        break
                    conn.sendall(frame(reply))
                assert seen == {"window-rules/list-outputs", "window-rules/list-wsets",
                                "window-rules/get-focused-output", "window-rules/list-views", KEYBOARD}
                state("ready")
                start = label("US", 0)
                # Withhold the echo on the event channel. Direct readback
                # must still update the language widget after a click.
                click_language(first=True)
                command, _ = listener.accept()
                with command:
                    command.settimeout(4)
                    assert receive(command)["method"] == KEYBOARD
                    command.sendall(frame(reply))
                    assert receive(command) == {"method": "wayfire/set-keyboard-state",
                                                "data": {"layout-index": 1}}
                    command.sendall(frame(OK))
                    assert receive(command)["method"] == KEYBOARD
                    command.sendall(frame(event["state"]))
                start = label("RU", start)
                send_keyboard(conn, reply)
                start = label("US", start)
                # Settle a conflicting modifier event by reading again.
                click_language()
                command, _ = listener.accept()
                with command:
                    command.settimeout(4)
                    assert receive(command)["method"] == KEYBOARD
                    command.sendall(frame(reply))
                    assert receive(command) == {"method": "wayfire/set-keyboard-state",
                                                "data": {"layout-index": 1}}
                    # Forward a real Shift event, then withhold Wayfire's
                    # layout echo while allowing the command to succeed.
                    with connect(path) as observer:
                        assert call(observer, WATCH, events=[CHANGE]) == OK
                        assert call(control, "stipc/feed_key", key="KEY_LEFTSHIFT", state=True) == OK
                        shift = receive(observer)
                        assert shift["event"] == CHANGE and shift["state"] == reply
                        send_keyboard(conn, shift["state"])
                        change(control, 1)
                        assert receive(observer)["state"]["layout-index"] == 1
                    command.sendall(frame(OK))
                    assert receive(command)["method"] == KEYBOARD
                    command.sendall(frame(call(control, KEYBOARD)))
                read_only(listener, call(control, KEYBOARD))
                start = label("RU", start)
                assert call(control, "stipc/feed_key", key="KEY_LEFTSHIFT", state=False) == OK
                change(control, 0)
                # GTK must keep processing events while the command worker
                # waits for a response. Close without acknowledging a write.
                click_language()
                command, _ = listener.accept()
                with command:
                    command.settimeout(4)
                    assert receive(command)["method"] == KEYBOARD
                    conn.sendall(frame({"event": CHANGE, "state": reply}))
                    start = label("US", start)
                    command.sendall(frame(event["state"]))
                    assert receive(command)["method"] == "wayfire/set-keyboard-state"
                # The newer US event wins over the old RU query. A failed
                # write must not be replayed, even if its reply was lost.
                read_only(listener, reply)
                assert " = 'RU', vstate:" not in log.read_text()[start:]
                print("PASS modifier and newer layout events reconciled without replay")
                start = check_popup(listener, conn, reply, event["state"], start)
                data = frame(event)
                conn.sendall(data[:2])
                time.sleep(0.03)
                conn.sendall(data[2:])
                start = label("RU", start)
                conn.sendall(data[:7])
                time.sleep(0.03)
                conn.shutdown(socket.SHUT_RDWR)

        state("disconnected")
        endpoint.unlink()
        endpoint.symlink_to(path)
        state("ready")
        start = label("US", start)
        click_language()
        start = label("RU", start)
        assert call(control, KEYBOARD)["layout-index"] == 1
        change(control, 0)
        label("US", start)
        print("PASS sfwbar recovered from late startup, rejection, timeout, invalid snapshot and mid-frame EOF")
    except Exception:
        print(log.read_text()[-3600:], file=sys.stderr)
        raise
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=4)


@contextmanager
def wayfire_session(*, extra_plugins="", extra_config=""):
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise RuntimeError("run inside scripts/run-isolated-session.py")
    path = runtime / "control.sock"
    config = runtime / "headless.ini"
    config.write_text(f"[core]\nplugins = autostart ipc ipc-rules stipc foreign-toplevel {extra_plugins}\nxwayland = false\n"
                      "[input]\nxkb_layout = us,ru\nxkb_rules = evdev\n"
                      "[autostart]\nautostart_wf_shell = false\n" + extra_config)
    env = dict(os.environ, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="gles2",
               _WAYFIRE_SOCKET=str(path))
    compositor = subprocess.Popen(["wayfire", "-c", config], env=env, stdout=subprocess.DEVNULL)
    try:
        display = wait_for(lambda: next((s.name for s in runtime.glob("wayland-*") if s.is_socket()), None),
                           "isolated display")
        wait_for(path.is_socket, "Wayfire IPC")
        # GTK requests portal settings on startup. Give the private D-Bus
        # activation environment the display created inside this test.
        subprocess.run(["dbus-update-activation-environment", f"WAYLAND_DISPLAY={display}"], check=True)
        with connect(path) as control:
            yield runtime, display, control, path
    finally:
        compositor.terminate()
        compositor.wait(timeout=5)


def run_session(scenario, *, extra_plugins="", extra_config=""):
    with wayfire_session(extra_plugins=extra_plugins, extra_config=extra_config) as session:
        scenario(Path(sys.argv[1]).resolve(strict=True), *session)


if __name__ == "__main__":
    run_session(exercise)
