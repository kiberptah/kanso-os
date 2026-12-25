#!/usr/bin/env python3
"""Exercise Wayfire consumers against a controllable Wayfire socket in a private desktop."""

import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
APPS = ("kanso-notifications", "kanso-window-menu", "kanso-switcher", "kanso-settings", "kanso-flatpak")


def build(app):
    name = app if app in ("kanso-settings", "kanso-flatpak") else f"{app}-daemon"
    records = subprocess.check_output([
        "cargo", "build", "--locked", "--manifest-path", ROOT / "apps" / app / "Cargo.toml",
        "--bin", name, "--message-format=json-render-diagnostics",
    ], text=True)
    return next(row["executable"] for row in map(json.loads, records.splitlines())
                if row.get("executable"))


def send(stream, payload):
    raw = json.dumps(payload).encode()
    stream.sendall(struct.pack("<I", len(raw)) + raw)


def receive(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.recv(length - len(data))
        if not chunk:
            raise EOFError("Wayfire client disconnected during a request")
        data.extend(chunk)
    return data


def request(stream, method):
    length, = struct.unpack("<I", receive(stream, 4))
    payload = json.loads(receive(stream, length))
    if payload["method"] != method:
        raise AssertionError(f"Expected {method}, got {payload}")
    return payload["data"]


def wait_status(control, payload=b'{"cmd":"status"}\n', **expected):
    """Also check the main loop still answers while the server withholds its reply."""
    deadline = time.monotonic() + 4
    last = None
    while time.monotonic() < deadline:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(1)
            try:
                client.connect(str(control))
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(0.02)
                continue
            client.sendall(payload)
            with client.makefile("rb") as reader:
                reply = json.loads(reader.readline())
            last = reply.get("state", reply.get("status", reply))
            if reply["ok"] and expected.items() <= last.items():
                return
        time.sleep(0.02)
    raise AssertionError(f"{control.name} expected {expected}, got {last}")


def subscribe(server, expected_event):
    stream, _ = server.accept()
    stream.settimeout(4)
    data = request(stream, "window-rules/events/watch")
    if expected_event not in data["events"]:
        raise AssertionError(f"Missing event {expected_event} in {data}")
    return stream


def notification_case(server, control):
    view = {"id": 5, "mapped": True, "type": "toplevel", "fullscreen": True, "activated": True}
    with subscribe(server, "view-fullscreen") as stream:
        send(stream, {"result": "ok"})
        request(stream, "window-rules/list-views")
        wait_status(control, wayfire_state="syncing")
        send(stream, [])
        request(stream, "window-rules/get-focused-output")
        # A map between the two replies invalidates the first part of the snapshot.
        send(stream, {"event": "view-mapped", "view": view})
        send(stream, {"result": "ok", "info": {"name": "DP-1"}})
        request(stream, "window-rules/list-views")
        send(stream, [view])
        request(stream, "window-rules/get-focused-output")
        send(stream, {"result": "ok", "info": {"name": "DP-2"}})
        wait_status(control, wayfire_state="ready", fullscreen_active=True,
                    effective_dnd=True, focused_output="DP-2")
    wait_status(control, wayfire_state="disconnected", effective_dnd=True)
    with subscribe(server, "output-gain-focus") as stream:
        send(stream, {"result": "ok"})
        request(stream, "window-rules/list-views")
        send(stream, [])
        request(stream, "window-rules/get-focused-output")
        send(stream, {"result": "ok", "info": None})
        wait_status(control, wayfire_state="ready", fullscreen_active=False,
                    effective_dnd=False, focused_output=None)
        send(stream, {"event": "output-gain-focus", "output": {"name": "DP-3"}})
        send(stream, {"event": "view-mapped", "view": view})
        wait_status(control, focused_output="DP-3", effective_dnd=True, dnd=False)
        subprocess.run(["notify-send", "Fullscreen test"], check=True)
        wait_status(control, visible_toast_count=0, unread_count=1)
        send(stream, {"event": "view-minimized", "view": {**view, "minimized": True}})
        wait_status(control, effective_dnd=False, dnd=False, visible_toast_count=1)


def menu_case(server, control):
    with subscribe(server, "view-show-window-menu") as stream:
        wait_status(control, wayfire_state="connecting", wayfire_connected=False)
        send(stream, {"error": "event unavailable"})
        wait_status(control, wayfire_state="disconnected", wayfire_connected=False)
    show = {"event": "view-show-window-menu", "view": {"id": 7, "type": "toplevel"},
            "position": {"x": 180, "y": 120}}
    with subscribe(server, "view-show-window-menu") as stream:
        send(stream, {"result": "ok"})
        send(stream, show)
        wait_status(control, wayfire_state="ready", wayfire_connected=True,
                    visible=True, target_view_id=7)
    wait_status(control, wayfire_state="disconnected", wayfire_connected=False,
                visible=False, target_view_id=None)
    with subscribe(server, "view-unmapped") as stream:
        send(stream, {"result": "ok"})
        wait_status(control, wayfire_state="ready", visible=False, target_view_id=None)
        send(stream, show)
        wait_status(control, visible=True)
        send(stream, {"event": "view-unmapped", "view": {"id": 7}})
        wait_status(control, visible=False, target_view_id=None)


def switcher_case(server, control):
    status_req = b'{"op":"status"}\n'
    output = {
        "id": 1, "name": "HEADLESS-1", "wset-index": 1,
        "geometry": {"x": 0, "y": 0, "width": 1280, "height": 720},
    }
    views = [
        {
            "id": 11, "app-id": "foot", "title": "Terminal", "type": "toplevel",
            "role": "toplevel", "mapped": True, "focusable": True, "minimized": False,
            "activated": True, "sticky": False, "output-id": 1, "output-name": "HEADLESS-1",
            "wset-index": 1, "last-focus-timestamp": 200, "parent": -1,
            "geometry": {"x": 10, "y": 10, "width": 600, "height": 400},
        },
        {
            "id": 12, "app-id": "firefox", "title": "Browser", "type": "toplevel",
            "role": "toplevel", "mapped": True, "focusable": True, "minimized": False,
            "activated": False, "sticky": False, "output-id": 1, "output-name": "HEADLESS-1",
            "wset-index": 1, "last-focus-timestamp": 100, "parent": -1,
            "geometry": {"x": 40, "y": 40, "width": 800, "height": 500},
        },
    ]

    def open_switcher(expected_cancel=None):
        result = {}

        def send_show():
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(4)
                client.connect(str(control))
                client.sendall(b'{"op":"show"}\n')
                with client.makefile("rb") as reader:
                    result["reply"] = json.loads(reader.readline())

        worker = threading.Thread(target=send_show)
        worker.start()
        with server.accept()[0] as cmd:
            cmd.settimeout(4)
            if expected_cancel is not None:
                cancel_method, expected_out = expected_cancel
                cancel_data = request(cmd, cancel_method)
                if cancel_data != {"output_id": expected_out}:
                    raise AssertionError(f"Expected {cancel_method} output_id={expected_out}, got {cancel_data}")
                send(cmd, {"result": "ok"})
            request(cmd, "window-rules/get-focused-output")
            send(cmd, {"info": output})
            request(cmd, "window-rules/list-outputs")
            send(cmd, [output])
            request(cmd, "window-rules/list-views")
            send(cmd, views)
        worker.join(timeout=4)
        if not result.get("reply", {}).get("visible"):
            raise AssertionError(f"Expected switcher visible, got {result}")

    with subscribe(server, "plugin-activation-state-changed") as stream:
        wait_status(control, status_req, wayfire_state="connecting")
        send(stream, {"error": "event unavailable"})
        wait_status(control, status_req, wayfire_state="disconnected")

    with subscribe(server, "plugin-activation-state-changed") as stream:
        send(stream, {"result": "ok"})
        wait_status(control, status_req, wayfire_state="ready", visible=False)
        # Scale active -> opening switcher cancels scale first, then activates.
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "scale", "state": True, "output": 1})
        time.sleep(0.05)
        open_switcher(expected_cancel=("scale/cancel", 1))
        # Activating scale while switcher is open cancels & hides switcher immediately.
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "scale", "state": True, "output": 1})
        wait_status(control, status_req, visible=False)
        # Switching from scale -> expo -> opening switcher cancels expo first.
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "scale", "state": False, "output": 1})
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "expo", "state": True, "output": 1})
        time.sleep(0.05)
        open_switcher(expected_cancel=("expo/cancel", 1))
        # Activating expo while switcher is open cancels & hides switcher immediately.
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "expo", "state": True, "output": 1})
        wait_status(control, status_req, visible=False)
        # Open again cleanly, then drop Wayfire connection: switcher must hide and drop stale state.
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "expo", "state": False, "output": 1})
        time.sleep(0.05)
        open_switcher()
    wait_status(control, status_req, wayfire_state="disconnected", visible=False)

    with subscribe(server, "plugin-activation-state-changed") as stream:
        send(stream, {"result": "ok"})
        wait_status(control, status_req, wayfire_state="ready", visible=False)
        open_switcher()
        send(stream, {"event": "plugin-activation-state-changed", "plugin": "scale", "state": True, "output": 1})
        wait_status(control, status_req, visible=False)


def opacity_case(server, runtime, pid):
    status = runtime / "kanso-opacity-watcher-wayfire.json"

    def wait_state(state):
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            if status.exists() and json.loads(status.read_text()) == {"state": state, "pid": pid}:
                return
            time.sleep(0.01)
        raise AssertionError(f"Opacity watcher did not reach {state}")

    def check_alpha(command, view_id, expected, reply=None):
        data = request(command, "wf/alpha/set-view-alpha")
        if data != {"view-id": view_id, "alpha": expected}:
            raise AssertionError(f"Unexpected opacity command {data}")
        send(command, reply if reply is not None else {"result": "ok"})

    def refresh(stream, views):
        send(stream, {"event": "view-focused", "view": views[-1] if views else None})
        command, _ = server.accept()
        command.settimeout(4)
        request(command, "window-rules/list-views")
        send(command, views)
        return command

    config = Path.home() / ".config/kanso/appearance.ini"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text("[opacity]\nunfocused_window_opacity = 0.75\n")
    toplevel = {"mapped": True, "type": "toplevel", "activated": False}
    for view_id in (5, 6):
        with subscribe(server, "view-focused") as stream:
            send(stream, {"result": "ok"})
            request(stream, "window-rules/list-views")
            wait_state("syncing")
            view = {**toplevel, "id": view_id}
            send(stream, [view])
            with server.accept()[0] as command:
                command.settimeout(4)
                check_alpha(command, view_id, 0.75)
            wait_state("ready")
            with refresh(stream, [{**view, "activated": True}]) as command:
                check_alpha(command, view_id, 1.0)
        wait_state("disconnected")

    # A missing alpha method is a capability change. Recover on the same
    # subscription and share each event's list connection with every write.
    missing = {"error": "No such method found!", "method": "wf/alpha/set-view-alpha"}
    closed = {"error": 'Error during execution of the handler for method "wf/alpha/set-view-alpha": '
                       'No view with id=7'}
    views = [{**toplevel, "id": 7}, {**toplevel, "id": 8, "activated": True}]
    with subscribe(server, "view-focused") as stream:
        send(stream, {"result": "ok"})
        request(stream, "window-rules/list-views")
        send(stream, views)
        with server.accept()[0] as command:
            command.settimeout(4)
            check_alpha(command, 7, 0.75, missing)
            if command.recv(1):
                raise AssertionError("Retried unavailable alpha in the same batch")
        wait_state("alpha-unavailable")
        with refresh(stream, []) as command:
            if command.recv(1):
                raise AssertionError("Unexpected update for an empty view list")
        wait_state("alpha-unavailable")
        with refresh(stream, views) as command:
            check_alpha(command, 7, 0.75, closed)
            check_alpha(command, 8, 1.0)
        wait_state("ready")
        with refresh(stream, views) as command:
            check_alpha(command, 7, 0.75, missing)
        wait_state("alpha-unavailable")
        with refresh(stream, views) as command:
            check_alpha(command, 7, 0.75)
            check_alpha(command, 8, 1.0)
        wait_state("ready")
        with refresh(stream, views) as command:
            check_alpha(command, 7, 0.75, {"error": "Unexpected handler failure"})
        wait_state("disconnected")


def flatpak_case(server, pid):
    for x in (100, 140):
        with subscribe(server, "view-geometry-changed") as stream:
            send(stream, {"result": "ok"})
            request(stream, "window-rules/list-views")
            geom = {"x": x, "y": 120, "width": 400, "height": 300}
            view = {"id": 15, "pid": pid, "mapped": True, "type": "toplevel",
                    "output-id": 1, "geometry": geom}
            send(stream, [view])
            query, _ = server.accept()
            with query:
                query.settimeout(4)
                request(query, "window-rules/output-info")
                send(query, {"geometry": {"x": 0, "y": 0, "width": 600, "height": 540}})
            # An offline move must survive the next content resize.
            send(stream, {"event": "view-geometry-changed",
                          "view": {**view, "geometry": {**geom, "width": 500}}})
            command, _ = server.accept()
            with command:
                command.settimeout(4)
                data = request(command, "window-rules/configure-view")
                if data["geometry"]["x"] != x - 50 or data["geometry"]["width"] != 500:
                    raise AssertionError(f"Unexpected pivot after resize {data}")
                send(command, {"result": "ok"})


def run_isolated(binaries):
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise SystemExit("Run this script without arguments to create a private desktop")
    for app, binary in zip(APPS, binaries, strict=True):
        endpoint = runtime / f"{app}-test.socket"
        control = runtime / f"{app}.sock"
        args = {"kanso-settings": ["watch-opacity"], "kanso-flatpak": ["demo"]}.get(app, [])
        with socket.socket(socket.AF_UNIX) as server, subprocess.Popen(
            [binary, *args], env={**os.environ, "WAYFIRE_SOCKET": str(endpoint)}
        ) as daemon:
            try:
                if not args:
                    payload = b'{"op":"status"}\n' if app == "kanso-switcher" else b'{"cmd":"status"}\n'
                    wait_status(control, payload, wayfire_state="disconnected")
                server.bind(str(endpoint))
                server.listen()
                server.settimeout(5)
                if app == "kanso-settings":
                    opacity_case(server, runtime, daemon.pid)
                elif app == "kanso-flatpak":
                    flatpak_case(server, daemon.pid)
                elif app == "kanso-switcher":
                    switcher_case(server, control)
                else:
                    case = notification_case if app == "kanso-notifications" else menu_case
                    case(server, control)
                print(f"[PASS] {app} recovered and resumed processing Wayfire events.", flush=True)
            finally:
                daemon.terminate()
                daemon.wait(timeout=5)


def main():
    if len(sys.argv) == len(APPS) + 2 and sys.argv[1] == "--isolated":
        run_isolated(sys.argv[2:])
        return
    if len(sys.argv) != 1:
        raise SystemExit("Usage: scripts/test-wayfire-daemons.py")
    binaries = [build(app) for app in APPS]
    subprocess.run([
        ROOT / "scripts/run-isolated-session.py", "--", "env", "WLR_BACKENDS=headless",
        "WLR_RENDERER=pixman", "GDK_BACKEND=wayland", "GIO_USE_VFS=local",
        "G_DEBUG=fatal-criticals", "timeout", "60", "cage", "--", sys.executable,
        Path(__file__).resolve(), "--isolated", *binaries,
    ], check=True, cwd=ROOT)


if __name__ == "__main__":
    main()
