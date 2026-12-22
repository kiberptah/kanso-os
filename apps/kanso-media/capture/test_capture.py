"""Exercise the capture helper against Kanso's actual Wayfire extensions."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import time

from scripts.tests.test_sfwbar_wayfire_session import call, wait_for, wayfire_session

CAPTURE = Path(__file__).resolve().with_name("kanso-media-capture")
TITLE = 'Two "identical" windows'
FRAME = 320 * 180 * 4


@contextmanager
def child(*args, **kwargs):
    process = subprocess.Popen(args, **kwargs)
    try:
        yield process
    finally:
        process.terminate()
        if process.stdout and not process.stdout.closed:
            process.communicate(timeout=3)
        else:
            process.wait(timeout=3)


def sources():
    return json.loads(subprocess.check_output([CAPTURE, "list"], timeout=5))


def window_ids():
    return {w["id"] for w in sources()["windows"] if w["app_id"] == "foot" and w["title"] == TITLE}


def frame(process):
    data = bytearray()
    until = time.monotonic() + 3
    while len(data) < FRAME:
        remaining = max(0, until - time.monotonic())
        assert select.select([process.stdout], [], [], remaining)[0], "capture stalled"
        part = os.read(process.stdout.fileno(), FRAME - len(data))
        assert part, "premature end of capture"
        data.extend(part)
    assert data[3::4] == bytes([255]) * (FRAME // 4)
    return data


def red_center(data):
    i = 4 * (90 * 320 + 160)
    return data[i + 2] > 190 and data[i] < 60


def exercise(control):
    output = wait_for(lambda: sources()["outputs"], "display")[0]
    assert output["width"] and output["height"]
    with child("foot", "-o", "colors-dark.background=ee0000", "-T", TITLE, "sleep", "20") as first:
        first_id = wait_for(window_ids, "terminal").pop()
        png = subprocess.check_output([CAPTURE, "still", first_id], timeout=3)
        assert png.startswith(b"\x89PNG\r\n\x1a\n")
        w, h = struct.unpack(">II", png[16:24])
        assert w > 320 and h > 180, "window screenshot should preserve the original size"
        args = [CAPTURE, "window", first_id, "320", "180", "20"]
        with child(*args, stdout=subprocess.PIPE) as app:
            assert red_center(frame(app))
            start = time.monotonic()
            for _ in range(6):
                data = frame(app)
                assert red_center(data)
                assert data[:4] == bytes([0, 0, 0, 255]), "missing letterbox"
            assert 0.18 < time.monotonic() - start < 2, "incorrect static frame cadence"
            view = call(control, "window-rules/get-focused-view")["info"]
            for width, height in [(1000, 160), (200, 650)]:
                call(control, "window-rules/configure-view", id=view["id"],
                     geometry=dict(x=0, y=0, width=width, height=height))

                def resized():
                    data = frame(app)
                    assert red_center(data)
                    side = data[4 * (90 * 320 + 10) + 2]
                    top = data[4 * (5 * 320 + 160) + 2]
                    return side > 190 and top == 0 if width > height else side == 0 and top > 190

                wait_for(resized, "new letterbox after resize")
            with child("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", TITLE, "sleep", "20"):
                wait_for(lambda: len(window_ids()) == 2, "matching titles")
                with child(CAPTURE, "output", output["name"], "320", "180", "20", "cursor",
                           stdout=subprocess.PIPE) as desktop:
                    for _ in range(4):
                        assert red_center(frame(app)), "window capture switched targets"
                        visible = frame(desktop)
                    assert visible[4 * (90 * 320 + 160)] > 190, "expected blue foreground"
                    first.terminate()
                    first.wait(timeout=3)
                    app.communicate(timeout=2)
                    assert app.returncode != 0, "closed source must stop the stream"
                    frame(desktop)
                    assert select.select([desktop.stdout], [], [], 2)[0]
                    assert len(os.read(desktop.stdout.fileno(), 1)) == 1
                    desktop.terminate()
                    tail, _ = desktop.communicate(timeout=1)
                    assert desktop.returncode == 0
                    assert (len(tail) + 1) % FRAME == 0, "SIGTERM cut a raw frame"
                    gone = subprocess.run(args, capture_output=True, timeout=3)
                    assert gone.returncode != 0 and not gone.stdout, "reused a stale id"


if __name__ == "__main__":
    with wayfire_session(extra_plugins="ext-toplevel") as (_, display, control, _):
        os.environ["WAYLAND_DISPLAY"] = display
        exercise(control)
    print("PASS: native PNG, independent streams, static pacing, resize, occlusion, graceful stop and stale ids")
