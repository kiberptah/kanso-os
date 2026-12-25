"""Exercise the capture helper against Kanso's actual Wayfire extensions."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import time
import tempfile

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


def encoded_capture(source, software, invalid=False, width=1280):
    # A still terminal should cost just a keyframe and a closing timestamp.
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, KANSO_MEDIA_ENCODE="replay")
        if software:
            env["KANSO_MEDIA_SOFTWARE"] = "1"
        if invalid:
            env["KANSO_MEDIA_VAAPI_DEVICE"] = "/dev/null"
        requested = ("1920", "1080", "60") if software else (str(width), "720", "30")
        with child(CAPTURE, "window", source, *requested, cwd=tmp, env=env,
                   stderr=subprocess.PIPE) as proc:
            listing = Path(tmp) / "segments.csv"
            wait_for(lambda: listing.exists() and listing.stat().st_size, "first encoded segment")
            time.sleep(0.35)
        log = proc.stderr.read().decode()
        print(log, end="")
        assert proc.returncode == 0, log
        info = json.loads((Path(tmp) / "encoder.json").read_text())
        assert info["format"] == [width, 720, 30], info
        if software:
            assert info["encoder"] == "CPU"
            assert "libx264" in log and "VA-API encoder on" not in log, log
        elif invalid:
            assert "using automatic encoder selection" in log, log
        elif env.get("KANSO_MEDIA_VAAPI_DEVICE"):
            path = ("triple-buffered OpenGL NV12" if width % 4 == 0 and env.get("KANSO_MEDIA_GPU_TRANSFER") == "1"
                    else "shared memory / h264_vaapi")
            assert path in log and "VA-API encoder on" in log, log
        elif env.get("KANSO_MEDIA_RENDER_DEVICE"):
            assert Path(env["KANSO_MEDIA_RENDER_DEVICE"]).resolve().name in info["encoder"], info
        rows = listing.read_text().splitlines()
        assert len(rows) >= 2, rows
        path = Path(tmp) / rows[0].split(",")[0]
        stream = json.loads(subprocess.check_output([
            "ffprobe", "-loglevel", "error", "-show_entries", "stream=width,height,avg_frame_rate",
            "-of", "json", path]))["streams"][0]
        assert (stream["width"], stream["height"], stream["avg_frame_rate"]) == (width, 720, "30/1"), stream
        packets = json.loads(subprocess.check_output([
            "ffprobe", "-loglevel", "error", "-show_entries", "packet=pts_time,flags",
            "-of", "json", path]))["packets"]
        assert "K" in packets[0]["flags"] and 2 <= len(packets) < 10, packets
        assert 0.95 < float(packets[-1]["pts_time"]) < 1, packets
        assert float(rows[-1].split(",")[2]) >= 1.25, rows
        rgb = subprocess.check_output(["ffmpeg", "-v", "error", "-i", path, "-frames:v", "1",
                                       "-vf", "crop=2:2", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        assert rgb[0] > 220 and max(rgb[1:3]) < 12, rgb


def encoded_resize(control, source, view):
    # Force replacement of all three capture targets. Check that the final
    # segment contains the new geometry and no pixels from recycled slots.
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, KANSO_MEDIA_ENCODE="record")
        with child(CAPTURE, "window", source, "320", "180", "60", cwd=tmp, env=env) as proc:
            listing = Path(tmp) / "segments.csv"
            wait_for(lambda: listing.exists() and listing.stat().st_size, "recorded frame")
            for w, h in [(1000, 160), (200, 650), (1000, 160)]:
                call(control, "window-rules/configure-view", id=view,
                     geometry=dict(x=0, y=0, width=w, height=h))
                time.sleep(0.3)
        assert proc.returncode == 0
        shapes = []
        for row in listing.read_text().splitlines():
            pixels = subprocess.check_output([
                "ffmpeg", "-v", "error", "-xerror", "-i", Path(tmp) / row.split(",")[0],
                "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "bgra", "-"])
            for i in range(0, len(pixels), FRAME):
                data = pixels[i:i+FRAME]
                assert red_center(data)
                side = data[4 * (90 * 320 + 10) + 2]
                top = data[4 * (5 * 320 + 160) + 2]
                shapes.append((side > 190, top > 190))
        assert (False, True) in shapes and shapes[-1] == (True, False), shapes


def exercise(control):
    output = wait_for(lambda: sources()["outputs"], "display")[0]
    assert output["width"] and output["height"]
    with child("foot", "-o", "colors-dark.background=ee0000", "-T", TITLE, "sleep", "40") as first:
        first_id = wait_for(window_ids, "terminal").pop()
        for software in (False, True):
            encoded_capture(first_id, software)
        encoded_capture(first_id, False, invalid=True)
        staging = os.environ.get("KANSO_MEDIA_GPU_TRANSFER") == "1" and os.environ.get("KANSO_MEDIA_VAAPI_DEVICE")
        if staging:
            # NV12 packing uses groups of four. Other even widths must fall back.
            encoded_capture(first_id, False, width=1278)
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
            if staging:
                encoded_resize(control, first_id, view["id"])
            with child("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", TITLE, "sleep", "40"):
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
