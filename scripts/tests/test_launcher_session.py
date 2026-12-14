#!/usr/bin/env python3
"""Exercise the launcher CLI, GTK daemon and notification path on a private display.

scripts/run-isolated-session.py -- python3 scripts/tests/test_launcher_session.py DIRECTORY_WITH_BINARIES
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import time


def wait_for(predicate):
    for _ in range(125):
        if result := predicate():
            return result
        time.sleep(0.04)
    raise RuntimeError(f"timed out waiting for {predicate}")


def exercise(binaries: Path, runtime: Path):
    from gi.repository import Gio, GLib

    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    name = "org.freedesktop.Notifications"
    result = bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "RequestName", GLib.Variant("(su)", (name, 4)), None, Gio.DBusCallFlags.NONE, 1500, None,
    )
    assert result.unpack() == (1,)
    messages = []

    def notify(_bus, _sender, _path, _iface, _method, args, request):
        messages.append(args.unpack())
        request.return_value(GLib.Variant("(u)", (1,)))

    signature = ["s", "u", "s", "s", "s", "as", "a{sv}", "i"]
    info = Gio.DBusNodeInfo.new_for_xml(
        f'<node><interface name="{name}"><method name="Notify">'
        + "".join(f'<arg type="{t}" direction="in"/>' for t in signature)
        + '<arg type="u" direction="out"/></method></interface></node>'
    )
    bus.register_object("/org/freedesktop/Notifications", info.interfaces[0], notify, None, None)

    applications = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    applications.mkdir(exist_ok=True)
    desktop = "org.test.LaunchFailure.desktop"
    (applications / desktop).write_text(
        f"[Desktop Entry]\nType=Application\nName=Probe <b>failure</b>\nPath={runtime}\n"
        f"Exec={runtime}/test-fail PRIVATE_ARG\nActions=new-window;\n\n"
        f"[Desktop Action new-window]\nName=New Window\nExec={runtime}/test-good\n"
    )
    # The disposable D-Bus has no systemd user manager. Preserve the argv
    # boundary and inherit stderr exactly as a successful scope launch would.
    for name, body in {
        "systemd-run": 'test "$1" = --user && test "$2" = --scope || exit 44\n'
                       'while [ "$1" != -- ]; do shift; done\nshift\nexec "$@"',
        "test-fail": "echo PRIVATE_STDERR >&2\necho failed >> calls\nexit 9",
        "test-good": "echo action >> calls",
    }.items():
        helper = runtime / name
        helper.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        helper.chmod(0o700)

    env = dict(os.environ, PATH=f"{runtime}:{os.environ['PATH']}")
    daemon = binaries / "kanso-launcher-daemon"

    def client(*args, expected=0):
        result = subprocess.run([binaries / "kanso-launcher", *args], env=env,
                                capture_output=True, timeout=5)
        assert result.returncode == expected, result
        return result.stdout

    def received():
        context = GLib.MainContext.default()
        while context.pending():
            context.iteration(False)
        return bool(messages)

    client("launch", desktop, expected=3)
    log = runtime / "stderr"
    with log.open("w") as stderr:
        proc = subprocess.Popen([daemon], env=env, stderr=stderr)
        try:
            sock = runtime / "kanso-launcher.sock"
            wait_for(sock.is_socket)
            assert json.loads(client("status", "--json"))["running"]
            inode = sock.stat().st_ino
            subprocess.run([daemon], env=env, check=True, timeout=4)
            assert sock.stat().st_ino == inode
            client("launch", "org.test.Unknown.desktop", expected=3)
            client("launch", desktop, "--action", "invalid", expected=3)
            client("launch", desktop)
            wait_for(received)
            assert "PRIVATE" not in repr(messages) and "<" not in messages[0][3]
            assert "PRIVATE_STDERR" in log.read_text()
            client("launch", desktop, "--action", "new-window")
            wait_for(lambda: (runtime / "calls").read_text() == "failed\naction\n")
            client("quit")
            assert proc.wait(timeout=4) == 0
            assert received() and len(messages) == 1
            assert not sock.exists()
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=4)
    print("PASS launcher IPC, socket ownership, desktop actions and sanitized startup failure")


def main():
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise RuntimeError("run inside scripts/run-isolated-session.py")
    conf = runtime / "headless.ini"
    conf.write_text("[core]\nplugins = autostart\nxwayland = false\n"
                    "[autostart]\nautostart_wf_shell = false\n")
    env = dict(os.environ, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="gles2",
               WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"))
    compositor = subprocess.Popen(["wayfire", "-d", "-c", conf], env=env, stdout=subprocess.DEVNULL)
    try:
        display = wait_for(lambda: next((s for s in runtime.glob("wayland-*") if s.is_socket()), None))
        os.environ["WAYLAND_DISPLAY"] = display.name
        exercise(Path(sys.argv[1]).resolve(strict=True), runtime)
    finally:
        compositor.terminate()
        compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
