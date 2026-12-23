#!/usr/bin/env python3
"""Exercise a packaged Wayfire (optional argument: extracted usr directory)."""

import os
from pathlib import Path
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent


def exercise(wayfire, runtime, log):
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk, GLib

    def wait_for(predicate, description):
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            if wayfire.poll() is not None:
                raise RuntimeError(f"Wayfire exited with status {wayfire.returncode}")
            GLib.MainContext.default().iteration(False)
            if predicate():
                return
            time.sleep(0.005)
        raise RuntimeError(f"Timed out waiting for {description}")

    def events():
        return [(int(words[1]), words[2]) for line in log.read_text().splitlines()
                if line.startswith("TEST ") and len(words := line.split()) == 3]

    def presented(kind, start):
        return any(event == kind for _, event in events()[start:])

    def paint(_widget, cr):
        cr.set_source_rgba(*color, 0.45)
        cr.paint()
        return True

    def check_client():
        # Read back a subsample. A successful commit of a blank or stale
        # buffer must not pass just because the compositor is still alive.
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        rgb = ppm.split(b"\n", 3)[3]
        sign = 1 if color[2] > color[0] else -1
        if sum((b - r) * sign > 30 for r, b in zip(rgb[::93], rgb[2::93])) < 1000:
            raise RuntimeError(f"Missing client color {color} after recovery")

    color = (0.1, 0.4, 0.8)
    window = Gtk.Window()
    window.set_decorated(False)
    window.set_visual(window.get_screen().get_rgba_visual())
    window.set_app_paintable(True)
    window.connect("draw", paint)
    window.set_default_size(420, 320)
    trigger = runtime / "fault"
    trigger.write_text("pyramid")
    start = len(events())
    window.show_all()
    wait_for(lambda: presented("pyramid", start), "cold blur allocation failure")
    first = next(i for i, (_, e) in enumerate(events()[start:], start) if e == "pyramid")
    wait_for(lambda: presented("plain", first), "unblurred foreground")
    trigger.unlink()
    check_client()
    wait_for(lambda: presented("blurred", first), "a normal blur pass")
    print("PASS pyramid: drew the client and restored blur", flush=True)

    for index, fault in enumerate(("begin", "swapchain", "fbo", "nested", "cursor", "submit",
                                   "commit", "aux", "texture", "transform")):
        start = len(events())
        trigger.write_text(fault)
        color = color[::-1]
        if fault == "transform":
            window.resize(952, 1100)
        else:
            window.resize(430 + index * 10, 320)
        window.queue_draw()
        count = 5 if fault == "begin" else 1
        wait_for(lambda: sum(e == fault for _, e in events()[start:]) >= count, fault)
        trigger.unlink()
        attempts = events()[start:]
        first = next(i for i, (_, e) in enumerate(attempts) if e == fault)
        failures = [t for t, e in attempts if e == fault]
        if fault == "begin":
            if any(b - a < 25 * 2**i for i, (a, b) in enumerate(zip(failures, failures[1:]))):
                raise RuntimeError(f"Render retries did not back off: {failures}")
        wait_for(lambda: presented("plain", start + first), "unblurred recovery")
        after = [e for _, e in events()[start + first:]]
        # Every hard failure must be discarded. The next complete frame
        # must be a full redraw, including for a previously idle client.
        recovery = after[:after.index("plain")]
        if "blurred" in recovery or (fault != "aux" and recovery[-2:] != ["acquire", "full"]):
            raise RuntimeError(f"Presented an incomplete frame after {fault}: {after}")
        wait_for(lambda: presented("blurred", start + first + len(recovery)), "automatic blur restoration")
        check_client()
        print(f"PASS {fault}: recovered in the same session", flush=True)
    window.destroy()


def main():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", ""))
    if not runtime.match("/tmp/kanso-test-*/run") or os.getenv("KANSO_ISOLATED_SESSION") != str(runtime):
        raise SystemExit(subprocess.call([
            HERE.parent / "run-isolated-session.py", "--", sys.executable, *sys.argv,
        ]))
    usr = Path(sys.argv[1] if len(sys.argv) > 1 else "/usr").resolve()
    shim = runtime / "faults.so"
    flags = subprocess.check_output(["pkg-config", "--cflags", "wlroots-0.20"], text=True).split()
    subprocess.run(["cc", "-shared", "-fPIC", "-Wall", "-Wextra", "-Werror", *flags,
                    HERE / "wayfire-render-faults.c", "-ldl", "-o", shim], check=True)
    config = runtime / "wayfire.ini"
    config.write_text("""[core]
plugins = window-rules blur
xwayland = false
background_color = 0.0 0.0 0.0 1.0
[output:HEADLESS-1]
mode = 1280x1440@60000
[window-rules]
rule_alpha = on created if type is "toplevel" then set alpha 0.9
[blur]
blur_by_default = type is "toplevel"
method = kawase
kawase_iterations = 2
kawase_degrade = 4
""")
    env = dict(os.environ, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="gles2",
               WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"),
               WAYFIRE_PLUGIN_PATH=str(usr / "lib/wayfire"), LD_LIBRARY_PATH=str(usr / "lib"),
               LD_PRELOAD=str(shim))
    log = runtime / "wayfire.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([usr / "bin/wayfire", "-c", config], env=env, cwd=runtime,
                                stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline and proc.poll() is None:
                sockets = [p for p in runtime.glob("wayland-*") if p.is_socket()]
                if sockets and "TEST " in log.read_text():
                    break
                time.sleep(0.02)
            else:
                raise RuntimeError("Headless Wayfire did not start")
            os.environ.update(WAYLAND_DISPLAY=sockets[0].name, GDK_BACKEND="wayland", GTK_CSD="0", GIO_USE_VFS="local")
            exercise(proc, runtime, log)
        except Exception:
            print(log.read_text()[-3000:], file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    main()
