#!/usr/bin/env python3
"""Run via scripts/run-isolated-session.py -- python3 scripts/tests/test_launch_feedback.py PLUGIN_DIR [THUNAR [--icons]]."""

import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time

from test_sfwbar_wayfire_session import call, connect, wait_for


def exercise(control, endpoint):
    def move(x, y):
        call(control, "stipc/move_cursor", x=float(x), y=float(y))
        time.sleep(.10)

    def pixels(x, y):
        # grim omits the real pointer. The ring belongs to the render pass.
        return subprocess.check_output(["grim", "-t", "ppm", "-g", f"{x},{y} 52x48", "-"],
                                       timeout=3)

    def start(child):
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sock:
            sock.sendto(struct.pack("=I", child.pid), str(endpoint))

    move(100, 100)
    blank = pixels(100, 85)
    with subprocess.Popen(["sleep", "15"]) as slow:
        start(slow)
        wait_for(lambda: pixels(100, 85) != blank, "startup ring")
        move(200, 200)
        assert pixels(100, 85) == blank
        assert pixels(200, 185) != blank
        with subprocess.Popen(["sleep", "15"]) as second:
            start(second)
            slow.terminate()
            slow.wait()
            time.sleep(.15)
            assert pixels(200, 185) != blank
            second.terminate()
        wait_for(lambda: pixels(200, 185) == blank, "exit")
    print("PASS cursor movement, concurrent startup and exit")

    with subprocess.Popen(["sleep", "15"]) as background:
        start(background)
        time.sleep(.15)
        assert pixels(200, 185) != blank
        time.sleep(10)
        assert pixels(200, 185) == blank
        background.terminate()
    print("PASS silent timeout")

    with subprocess.Popen(["sh", "-c", "sleep .6; foot -e sleep 6; true"]) as gui:
        start(gui)
        wait_for(lambda: pixels(200, 185) != blank, "second startup ring")
        wait_for(lambda: any(v["app-id"] == "foot" for v in call(
            control, "window-rules/list-views")), "descendant window")
        time.sleep(.35)
        frame = pixels(200, 185)
        time.sleep(.13)
        assert pixels(200, 185) == frame and gui.poll() is None
        gui.terminate()
    print("PASS descendant window stopped the ring")


def exercise_thunar(control, runtime, binary, icons):
    # The shipped Details layout places the first filename below the column headings.
    root = Path(__file__).resolve().parents[2]
    settings = Path("xfce4/xfconf/xfce-perchannel-xml/thunar.xml")
    target = Path(os.environ["XDG_CONFIG_HOME"]) / settings
    target.parent.mkdir(parents=True, exist_ok=True)
    template = (root / "configs/skel/.config" / settings).read_text()
    if icons:
        template = template.replace("ThunarDetailsView", "ThunarIconView").replace("100_PERCENT", "75_PERCENT")
    target.write_text(template.replace('value="741"', 'value="540"'))
    directory = Path.home() / "Programs"
    directory.mkdir()
    marker = Path.home() / "ran"
    subprocess.run(["cc", "-x", "c", "-", "-o", directory / "probe"], check=True, input=b"""
        #include <stdio.h>
        #include <unistd.h>
        int main(void) {
            FILE *out = fopen("../ran", "a");
            if (!out) return 2;
            fputs("started", out);
            fclose(out);
            sleep(2);
            return 1;
        }
    """)
    log = runtime / "notifications"
    with log.open("w") as output, subprocess.Popen(
        ["dbus-monitor", "--session", "interface='org.freedesktop.Notifications'"], stdout=output
    ) as monitor, subprocess.Popen([binary, directory]) as thunar:
        try:
            view = wait_for(lambda: next((v for v in call(control, "window-rules/list-views")
                                         if v["app-id"].lower() == "thunar" and v["mapped"]
                                         and v["geometry"]["width"] > 0), None), "mapped Thunar")
            time.sleep(.5)
            dx, dy = (238, 124) if icons else (242, 117)
            x, y = int(view["geometry"]["x"]) + dx, int(view["geometry"]["y"]) + dy
            call(control, "stipc/move_cursor", x=float(x), y=float(y))
            time.sleep(.12)
            for _ in range(2):
                for mode in ("press", "release"):
                    call(control, "stipc/feed_button", combo="BTN_LEFT", mode=mode)
                    time.sleep(.04)
            wait_for(marker.exists, "executable double-click")

            def sample():
                return subprocess.check_output(["grim", "-t", "ppm", "-g",
                                                f"{x + 16},{y - 6} 22x21", "-"], timeout=3)

            # In Details include the fixed leading gutter and every visible column.
            pane_width = int(view["geometry"]["width"]) - 180
            left, top, width, height = (-54, -42, 112, 71) if icons else (-62, -14, pane_width, 28)

            def tile():
                ppm = subprocess.check_output(["grim", "-t", "ppm", "-g",
                                               f"{x + left},{y + top} {width}x{height}", "-"], timeout=3)
                return ppm.split(b"\n", 3)[3]

            # Sample both halves of the sweep, then the selection after it clears.
            start = time.monotonic()
            frames = []
            for delay in (.03, .09, .15, .21, .27, .33, .39, .45, .52, .90):
                time.sleep(max(0, start + delay - time.monotonic()))
                frames.append(tile())
            cleared = frames.pop()
            frame = sample()
            time.sleep(.2)
            assert frame != sample(), "ring did not animate"
            wait_for(lambda: "member=Notify" in log.read_text(), "early exit notification")
            settled = tile()

            for rows in (range(7), range(height - 7, height)):
                # Exclude the pointer ring in Details. In Icons these strips
                # are above the icon and below the label, clear of the ring.
                offsets = [3 * (row * width + col) for row in rows for col in range(width)
                           if icons or not 74 <= col <= 110]

                def delta(active, i):
                    return max(abs(active[i + c] - settled[i + c]) for c in range(3))

                def changed_columns(active):
                    return [(i // 3) % width for i in offsets if delta(active, i) > 10]

                centers = []
                if not icons:
                    gutter = [i for i in offsets if (i // 3) % width < 4]
                    assert max(delta(f, i) for f in frames[:3] for i in gutter) > 5, "unlit gutter"
                end = [i for i in offsets if (i // 3) % width >= width - 3]
                for active in frames:
                    # At 13% opacity even full contrast changes a channel by at most 34.
                    assert max(delta(active, i) for i in offsets) <= 34, "bright glint outline"
                    assert max(delta(active, i) for i in end) <= 4, "glint cut off at right edge"
                    columns = changed_columns(active)
                    if len(columns) >= 45:
                        centers.append(sum(columns) / len(columns))
                assert centers and centers[-1] - centers[0] > width * .35, f"missing moving glint: {centers}"
                assert not changed_columns(cleared), "launch glint did not clear"
            print("PASS borderless glint crosses the selection, fades and clears")
            assert marker.read_text() == "started"
            assert log.read_text().count("member=Notify") == 1
            assert "probe" in log.read_text()
            print("PASS one Thunar double-click launch, ring and early failure notification")
        finally:
            thunar.terminate()
            monitor.terminate()


def main():
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise RuntimeError("run inside scripts/run-isolated-session.py")
    conf = runtime / "headless.ini"
    conf.write_text("[core]\nplugins = autostart ipc ipc-rules stipc kanso-launch-feedback\n"
                    "xwayland = false\n[autostart]\nautostart_wf_shell = false\n")
    ipc = runtime / "control.sock"
    env = dict(os.environ, _WAYFIRE_SOCKET=str(ipc), WLR_BACKENDS="headless",
               WAYFIRE_PLUGIN_PATH=str(Path(sys.argv[1]).resolve()), WLR_HEADLESS_OUTPUTS="1",
               WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"))
    compositor = subprocess.Popen(["wayfire", "-d", "-c", conf], env=env)
    try:
        endpoint = wait_for(lambda: next(runtime.glob("kanso-launch-wayland-*"), None), "plugin")
        os.environ["WAYLAND_DISPLAY"] = endpoint.name.removeprefix("kanso-launch-")
        wait_for(ipc.is_socket, "IPC")
        with connect(ipc) as control:
            if len(sys.argv) > 2:
                exercise_thunar(control, runtime, Path(sys.argv[2]).resolve(), "--icons" in sys.argv)
            else:
                exercise(control, endpoint)
            original = conf.read_text()
            conf.write_text(original.replace(" kanso-launch-feedback", ""))
            wait_for(lambda: not endpoint.exists(), "plugin unload")
            conf.write_text(original)
            wait_for(endpoint.is_socket, "plugin reload")
            print("PASS Wayfire plugin hot reload")
    finally:
        compositor.terminate()
        compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
