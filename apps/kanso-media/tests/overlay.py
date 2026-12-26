#!/usr/bin/env python3
"""Exercise the debug overlay with the shipped shortcuts on headless Wayfire.

scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/overlay.py [--full]
"""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

APP = Path(__file__).resolve().parents[1]
ROOT = APP.parents[1]
SKEL = ROOT / "configs/skel/.config"
sys.path.insert(0, str(ROOT))
from scripts.tests.test_sfwbar_wayfire_session import call, wait_for, wayfire_session


def cli(action):
    return json.loads(subprocess.check_output(["kanso-media", action], timeout=6))


def check_clip(path, expected, color):
    probe = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries", "stream=codec_type:format=duration",
        "-of", "json", path,
    ], timeout=5))
    assert [s["codec_type"] for s in probe["streams"]].count("video") == 1, probe
    duration = float(probe["format"]["duration"])
    assert expected - 0.2 <= duration <= expected + 0.1, (path, duration, expected)
    rgb = subprocess.check_output([
        "ffmpeg", "-v", "error", "-ss", str(duration / 2), "-i", path,
        "-frames:v", "1", "-vf", "crop=2:2", "-f", "rawvideo", "-pix_fmt", "rgb24", "-",
    ], timeout=5)[:3]
    assert len(rgb) == 3 and max(abs(a - b) for a, b in zip(rgb, bytes.fromhex(color))) < 12, list(rgb)
    print(f"{path.name}  {duration:.2f}s  RGB {tuple(rgb)}", flush=True)


def exercise(control, runtime, full, stack, policy=False, regions=False):
    def start(*args, **kwargs):
        child = subprocess.Popen(args, **kwargs)
        stack.callback(child.wait, timeout=3)
        stack.callback(child.terminate)
        return child

    def geometry(app="kanso-media"):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app), None)

    def capture_click(x, y):
        rect = wait_for(geometry, "three Media panels")
        click((rect["width"] - 500) / 2 + x, rect["height"] - y)

    def check_backdrop():
        # Check the composited pixels: always-on tint without blur on the
        # backdrop, zero outer glow around the panel, and legible panel text.
        panel = wait_for(geometry, "panel above backdrop")
        target = geometry("foot")
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        _, size, _, rgb = ppm.split(b"\n", 3)
        width, _ = map(int, size.split())

        def row(x, y, count):
            start = (int(y) * width + int(x)) * 3
            return rgb[start:start + count * 3:3]

        # Tint reduces the contrast of the red window against the desktop while
        # keeping the edge sharp (no fullscreen backdrop blur).
        edge = row(target["x"] - 64, target["y"] + 32, 128)
        span = max(edge) - min(edge)
        step = max(abs(a - b) for a, b in zip(edge, edge[1:]))
        assert 50 < span < 105, span
        assert step > span / 2, (span, step)
        # No outer glow/shadow halo immediately outside the panel border.
        y = panel["y"] + 150
        assert row(panel["x"] - 32, y, 32) == row(panel["x"] - 64, y, 32), "glow or halo"
        title = b"".join(row(panel["x"] + 20, panel["y"] + y, 240) for y in range(18, 62))
        assert max(title) - min(title) > 125, "panel behind backdrop"

    def shortcut(*keys):
        for down, seq in [(True, keys), (False, reversed(keys))]:
            for key in seq:
                call(control, "stipc/feed_key", key="KEY_" + key, state=down)

    def click(x, bottom, button="BTN_LEFT"):
        rect = wait_for(geometry, "overlay")
        call(control, "stipc/move_cursor", x=int(rect["x"] + x),
             y=int(rect["y"] + rect["height"] - bottom))
        time.sleep(0.06)
        call(control, "stipc/feed_button", combo=button, mode="full")

    def export(color):
        directory = Path.home() / "Videos/Captures"
        before = set(directory.glob("*.mp4"))
        shortcut("LEFTMETA", "LEFTALT", "G")
        deadline = time.monotonic() + 30
        while not (saved := set(directory.glob("*.mp4")) - before):
            assert time.monotonic() < deadline, ("export timed out", cli("status"))
            time.sleep(0.1)
        path, = saved
        check_clip(path, cli("status")["held_seconds"], color)

    target_process = start("foot", "-o", "colors-dark.background=ee0000", "-T", "Target", "sleep", "160")
    wait_for(lambda: geometry("foot"), "red target")
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/media.json"
    if regions:
        config.write_text(json.dumps(dict(sound="Silent")))
        start("kanso-media-daemon")
        wait_for((runtime / "kanso-media.sock").is_socket, "Media daemon")
        directory = Path.home() / "Videos/Captures"
        subprocess.run(["kanso-media", "toggle"], check=True)
        wait_for(geometry, "home")
        time.sleep(0.4)
        capture_click(295, 185)
        wait_for(lambda: not geometry(), "GIF picker")
        time.sleep(0.4)
        shortcut("ESC")
        time.sleep(0.4)
        assert not cli("status")["recording"] and not list(directory.glob("*.gif"))

        def recording_layers():
            return [v["geometry"] for v in call(control, "window-rules/list-views")
                    if v["mapped"] and v["app-id"] == "kanso-media-recording"]

        for x, ext in [(140, "mp4"), (295, "gif")]:
            subprocess.run(["kanso-media", "toggle"], check=True)
            wait_for(geometry, "home")
            time.sleep(0.4)
            capture_click(x, 185)
            wait_for(lambda: not geometry(), "region selector")
            time.sleep(0.35)
            target = geometry("foot")
            top = target["y"] + 40
            if ext == "gif":
                display = call(control, "window-rules/list-outputs")[0]["geometry"]
                top = display["height"] - 181
                view = next(v for v in call(control, "window-rules/list-views") if v["app-id"] == "foot")
                call(control, "window-rules/configure-view", id=view["id"],
                     geometry=dict(target, y=int(display["height"] - target["height"])))
                time.sleep(0.2)
            for offset, mode in [(0, "press"), (1, "release")]:
                call(control, "stipc/move_cursor", x=target["x"] + 40 + offset * 320,
                     y=top + offset * 180)
                time.sleep(0.1)
                call(control, "stipc/feed_button", combo="BTN_LEFT", mode=mode)
            wait_for(lambda: cli("status")["recording"], "region recording")
            wait_for(lambda: list(directory.glob(".kanso-media-*/encoder.json")), "first frame")
            time.sleep(1.3)
            layers = recording_layers()
            assert len(layers) == 5, layers
            hud, = [g for g in layers if min(g["width"], g["height"]) > 2]
            left = int(target["x"] + 40)
            bottom = int(top + (179 if ext == "gif" else 181))
            ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
            _, dimensions, _, rgb = ppm.split(b"\n", 3)
            width = int(dimensions.split()[0])
            for px, py in [(left - 1, top + 30), (left + 321, top + 30),
                           (left + 80, top - 1), (left + 80, bottom)]:
                pos = (int(py) * width + px) * 3
                r, g, b = rgb[pos:pos+3]
                assert r > 200 and 80 < g < 150 and 80 < b < 150, (px, py, r, g, b, layers)
            assert hud and abs(hud["x"] + hud["width"] / 2 - (target["x"] + 200)) <= 1, hud
            if ext == "gif":
                assert hud["y"] + hud["height"] == top - 8, hud
            else:
                assert hud["y"] == top + 181 + 8, hud
            if ext == "gif":
                subprocess.run(["kanso-media", "pause"], check=True)
                wait_for(lambda: cli("status")["recording"][1], "GIF paused")
                wait_for(lambda: len(recording_layers()) == 1, "outline hidden during pause")
                target_process.terminate()
                target_process.wait(timeout=3)
                wait_for(lambda: not geometry("foot"), "desktop exposed")
                subprocess.run(["kanso-media", "pause"], check=True)
                wait_for(lambda: not cli("status")["recording"][1], "GIF resumed")
                wait_for(lambda: len(recording_layers()) == 5, "outline restored")
                time.sleep(0.8)
            subprocess.run(["kanso-media", "record"], check=True)
            path, = wait_for(lambda: list(directory.glob(f"*.{ext}")), "region export")
            wait_for(lambda: not recording_layers(), "outline removed on stop")
            streams = json.loads(subprocess.check_output([
                "ffprobe", "-v", "error", "-show_streams", "-of", "json", path]))["streams"]
            stream, = streams
            # slurp includes both endpoints. H.264 uses even dimensions.
            size = (321, 181) if ext == "gif" else (320, 180)
            assert (stream["width"], stream["height"]) == size, stream
            assert stream["codec_name"] == ("gif" if ext == "gif" else "h264")
            if ext == "gif":
                pixels = subprocess.check_output([
                    "ffmpeg", "-v", "error", "-i", path, "-vf", "scale=1:1",
                    "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                assert pixels[0] > 200 and pixels[-3] < 100, (pixels[:3], pixels[-3:])
                assert 1.8 <= float(stream["duration"]) <= 2.5, stream
                # At the display boundary the frame is drawn inside the selection.
                # The exported bottom edge must still show the underlying desktop.
                edge = subprocess.check_output([
                    "ffmpeg", "-v", "error", "-i", path, "-vf", "crop=1:2:80:179",
                    "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                assert edge and max(edge[-6:]) < 100, edge[-6:]
                print("PASS  Animated GIF preserves selected pixels across pause and resume")
            else:
                check_clip(path, 1.3, "ee0000")
            assert not cli("--check")["desktop"]
        return
    if policy:
        def command(action):
            subprocess.run(["kanso-media", action], check=True, timeout=6)

        def idle(daemon):
            # Check actual processes in addition to the daemon's status flags.
            time.sleep(2.3)
            state = cli("status")
            assert not state["replay_enabled"] and not state["replay"] and not state["encoders"], state
            assert not any((runtime / "kanso-media").rglob("*.mkv"))
            for task in Path(f"/proc/{daemon.pid}/task").glob("*/children"):
                try:
                    for pid in task.read_text().split():
                        exe = Path(f"/proc/{pid}/exe").resolve(strict=True)
                        assert exe.name not in {"ffmpeg", "parec", "kanso-media-capture"}, exe
                except FileNotFoundError:
                    pass

        daemon = start("kanso-media-daemon")
        wait_for((runtime / "kanso-media.sock").is_socket, "Media daemon")
        idle(daemon)
        command("toggle")
        home = wait_for(geometry, "Media home with replay off")
        time.sleep(0.3)
        click(230, home["height"] - 34)
        wait_for(lambda: geometry("kanso-media-performance"), "pin before starting replay")
        capture_click(408, 285)
        wait_for(lambda: cli("status")["voice"], "enable microphone capture")
        capture_click(110, 247)
        wait_for(lambda: cli("--check")["desktop"], "desktop replay")
        capture_click(60, 185)
        settings = wait_for(lambda: geometry() if geometry() != home else None, "Replay settings")
        assert not cli("status")["replay_enabled"]
        click(settings["width"] - 60, settings["height"] - 96)
        wait_for(lambda: len(cli("status")["encoders"]) == 2, "enable replay from home")
        assert geometry() == settings, "enabling replay dismissed settings"
        assert geometry("kanso-media-performance"), "pin disappeared during replay"
        wait_for(lambda: (cli("status")["replay_seconds"] or 0) >= 2, "live replay timer")
        assert geometry() == settings
        command("save")
        directory = Path.home() / "Videos/Captures"
        replay, = wait_for(lambda: list(directory.glob("*.mp4")), "save while buffering")
        held = cli("status")["held_seconds"]
        assert held >= 2, held
        check_clip(replay, held, "ee0000")
        wait_for(lambda: cli("status")["replay_seconds"] > held, "timer after saving")
        def producers():
            return {p.parent for p in (runtime / "kanso-media").rglob("encoder.json")}
        active = producers()
        command("toggle")
        wait_for(lambda: not geometry(), "dismiss after enabling")
        command("toggle")
        home = wait_for(geometry, "return to home")
        time.sleep(0.3)
        assert cli("status")["buffering"], "replay paused on home"
        time.sleep(1.2)
        capture_click(417, 34)
        wait_for(lambda: geometry() == settings, "reopen settings")
        wait_for(lambda: (cli("status")["replay_seconds"] or 0) > held, "timer after reopening")
        assert active and active == producers(), "reopening Media rotated the replay producers"
        click(235, settings["height"] - 290)
        wait_for(lambda: cli("status")["replay_seconds"] is None, "freeze for Trim")
        frozen = cli("status")["held_seconds"]
        assert frozen > held, (held, frozen)
        time.sleep(1.1)
        assert cli("status")["held_seconds"] == frozen
        assert not cli("status")["buffering"]
        shortcut("ESC")
        wait_for(lambda: geometry() == home, "return from Trim")
        wait_for(lambda: cli("status")["buffering"], "resume on leaving Trim")
        capture_click(176, 247)
        wait_for(lambda: not cli("--check")["desktop"], "window replay")
        command("toggle")
        wait_for(lambda: not geometry(), "dismiss after source change")
        target_process.terminate()
        target_process.wait(timeout=3)
        wait_for(lambda: len(cli("status")["encoders"]) == 1, "desktop replay")
        assert cli("status")["replay_enabled"]
        start("foot", "-a", "next-app", "sleep", "90")
        wait_for(lambda: len(cli("status")["encoders"]) == 2, "follow next app")
        print("PASS  Replay stays enabled across app and desktop transitions")
        command("lock")
        locked = cli("status")
        assert locked["voice"] and not locked["replay"], locked
        daemon.terminate()
        daemon.wait(timeout=4)
        daemon = start("kanso-media-daemon")
        wait_for(lambda: len(cli("status").get("encoders", [])) == 2, "active replay encoders")
        assert cli("status")["voice"], "restart reset microphone capture"
        wait_for(lambda: geometry("kanso-media-performance"), "restore pin on restart")
        command("toggle")
        home = wait_for(geometry, "Media home")
        time.sleep(0.3)
        capture_click(417, 34)
        settings = wait_for(lambda: geometry() if geometry() != home else None, "settings")
        time.sleep(0.25)
        click(settings["width"] - 60, settings["height"] - 96)
        wait_for(lambda: not cli("status")["replay"], "stop replay")
        command("toggle")
        wait_for(lambda: not geometry(), "dismiss Media")
        idle(daemon)
        daemon.terminate()
        daemon.wait(timeout=4)
        config.write_text(json.dumps({**json.loads(config.read_text()), "close_on_record": True}))
        daemon = start("kanso-media-daemon")
        idle(daemon)
        assert cli("status")["voice"], "disabling replay reset microphone capture"
        command("record")
        profiles = wait_for(lambda: cli("status")["encoders"], "manual capture")
        assert len(profiles) == 1 and profiles[0].startswith("Window"), profiles
        print("Manual", profiles, flush=True)
        time.sleep(1.5)
        command("record")
        saved, = wait_for(lambda: set(directory.glob("*.mp4")) - {replay}, "manual export")
        probe = subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "v:0",
            "-show_entries", "stream=height", "-of", "csv=p=0", saved], text=True).strip()
        assert f"{probe}p" in profiles[0], (probe, profiles)
        idle(daemon)
        print("PASS  No background capture after disable, restart or manual recording")
        command("toggle")
        wait_for(geometry, "open with auto-close enabled")
        capture_click(100, 115)
        wait_for(lambda: cli("status")["recording"] and not geometry(), "opt-in auto-close")
        time.sleep(1.2)
        command("record")
        wait_for(lambda: len(list(directory.glob("*.mp4"))) == 3, "auto-close recording saved")
        print("PASS  Opt-in auto-close starts a window recording")
        return
    config.write_text(json.dumps(dict(replay_enabled=True)))
    # Stall a real discovery step until the panel opens and dismisses.
    # A synchronous probe or a stale response will fail this sequence.
    gate = runtime / "gate"
    gate.mkdir()
    probe = gate / "pactl"
    probe.write_text("""#!/usr/bin/env python3
import sys, time
from pathlib import Path
gate = Path(__file__).parent
if sys.argv[1:] == ["set-sink-input-mute", "2", "toggle"]:
    (gate / "app-muted").touch()
if sys.argv[1:] == ["set-sink-mute", "8", "toggle"]:
    (gate / "master-muted").touch()
(gate / 'started').touch()
for _ in range(400):
    if (gate / 'release').exists():
        break
    time.sleep(0.02)
(gate / 'finished').touch()
print('[]')
""")
    probe.chmod(0o700)
    # Simulate the first-frame watchdog on a sleeping output. The window
    # producer must survive the retry and keep its original clock.
    helper = gate / "kanso-media-capture"
    helper.write_text("""#!/usr/bin/env python3
import os, signal, sys
from pathlib import Path
gate = Path(__file__).parent
if sys.argv[1] == "window":
    with (gate / "windows").open("a") as log:
        print(os.getpid(), file=log)
if sys.argv[1] == "output":
    if not (gate / "timeout").exists():
        (gate / "timeout").touch()
        os.kill(os.getpid(), signal.SIGALRM)
    (gate / "retried").touch()
os.execv(os.environ["NATIVE_CAPTURE"], sys.argv)
""")
    helper.chmod(0o700)
    volume = gate / "kanso-volume"
    volume.write_text("""#!/usr/bin/env python3
import json, sys
from pathlib import Path
muted = Path(__file__).with_name("muted")
if sys.argv[1:] == ["mic-mute", "toggle"]:
    muted.touch()
elif sys.argv[1:] == ["list", "--json"]:
    print(json.dumps(dict(
        connected=True,
        master=dict(sink_index=8, volume_percent=68, muted=muted.with_name("master-muted").exists()),
        outputs=[dict(index=8, name="headphones", description="Headphones")],
        apps=[dict(index=i, name=n, muted=i==2 and muted.with_name("app-muted").exists(), volume_percent=i*25)
              for i, n in enumerate(["Firefox", "Music", "Discord"], 1)],
        default_mic=dict(available=True, description="Test", muted=muted.exists()))))
else:
    sys.exit(1)
""")
    volume.chmod(0o700)
    start("kanso-media", "daemon", env=dict(os.environ, NATIVE_CAPTURE=str(APP / "capture/kanso-media-capture"), PATH=f"{gate}:{os.environ['PATH']}"))
    wait_for((runtime / "kanso-media.sock").is_socket, "Media daemon")
    wait_for(lambda: cli("status")["running"], "awake service")
    assert not geometry() and not geometry("kanso-media-backdrop")
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "Super+G while discovering")
    wait_for((gate / "started").exists, "slow source probe")
    wait_for(lambda: geometry("kanso-media-backdrop"), "tinted backdrop")
    check_backdrop()
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "dismiss during discovery")
    assert not (gate / "finished").exists()
    (gate / "release").touch()
    wait_for((gate / "finished").exists, "discovery released")
    time.sleep(0.1)
    assert not geometry()
    print("PASS  Immediate open and dismissal during stalled discovery")
    wait_for(lambda: cli("status")["replay"], "automatic replay after login")
    wait_for((gate / "retried").exists, "retry after first-frame timeout")
    assert len((gate / "windows").read_text().splitlines()) == 1, "restarted healthy window"
    print("PASS  Display watchdog preserves the window producer")
    # Reset the deliberately staggered streams before testing equal durations.
    subprocess.run(["kanso-media", "lock"], check=True, timeout=6)
    assert not cli("status")["replay"]
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "first invocation after lock")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry() and cli("status")["replay"], "rearm after lock")
    for i in range(3):
        shortcut("LEFTMETA", "G")
        check_backdrop()
        panel = geometry()
        x = int(panel["x"]) - 10 if i else 30
        call(control, "stipc/move_cursor", x=x, y=int(panel["y"]) + 50)
        time.sleep(0.06)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        wait_for(lambda: not geometry() and not geometry("kanso-media-backdrop"), "outside click")
    print("PASS  Always-on tinted backdrop, zero glow, and panel contrast across opens")
    shortcut("LEFTMETA", "G")
    panel = wait_for(geometry, "Super+G")
    wait_for(lambda: cli("status")["buffering"], "home replay ready")
    defaults = cli("--check")
    assert not defaults["desktop"] and defaults["encoder"] == "Automatic", defaults
    assert defaults["quality"] == 0 and defaults["record_quality"] == 2, defaults
    capture_click(288, 285)
    wait_for(lambda: cli("--check")["sound"] == "App", "disable system in window mode")
    capture_click(288, 285)
    wait_for(lambda: cli("--check")["sound"] == "System", "enable system in window mode")
    capture_click(110, 247)
    wait_for(lambda: cli("--check")["desktop"], "opt in to desktop capture")
    assert cli("status")["replay"] and cli("--check")["desktop"]
    # Each side panel is 302 px plus a 16 px gutter, around 500 px of capture controls.
    assert 1136 <= panel["width"] < 1180 and panel["height"] < 420, panel
    capture_click(416, 138)
    wait_for((gate / "muted").exists, "microphone toggle on Capture")
    capture_click(550, 163)
    wait_for((gate / "app-muted").exists, "mute second stream by ID")
    capture_click(550, 329)
    wait_for((gate / "master-muted").exists, "mute output by ID")
    assert not cli("status")["voice"], "system microphone changed capture consent"
    capture_click(408, 285)
    wait_for(lambda: cli("status")["voice"], "include voice")
    capture_click(408, 285)
    wait_for(lambda: not cli("status")["voice"], "exclude voice")
    assert cli("--check")["sound"] == "System", "default full mix"
    capture_click(288, 285)
    wait_for(lambda: cli("--check")["sound"] == "App", "disable system sounds")
    capture_click(288, 285)
    wait_for(lambda: cli("--check")["sound"] == "System", "full mix")
    capture_click(147, 285)
    wait_for(lambda: cli("--check")["sound"] == "Silent", "exclude all playback")
    capture_click(147, 285)
    wait_for(lambda: cli("--check")["sound"] == "App", "app only")
    capture_click(417, 34)
    settings = wait_for(lambda: geometry() if geometry() and geometry() != panel else None, "settings")
    wait_for(lambda: cli("status")["replay_seconds"] is not None, "combined Capture and Replay")
    assert cli("status")["buffering"]
    assert geometry() == settings, "settings geometry changed"
    click(40, settings["height"] - 38)
    wait_for(lambda: geometry() == panel, "home geometry restored after settings")
    click(panel["width"] - 35, panel["height"] - 34)
    wait_for(lambda: geometry() != panel, "separate audio controls")
    assert cli("status")["buffering"], "audio controls stopped replay"
    shortcut("ESC")
    wait_for(lambda: geometry() == panel, "return from audio controls")
    # A data-control owner cannot be attributed by Wayfire for Flatpak paste.
    (gate / "wl-copy").symlink_to("/usr/bin/false")
    sample = Path.home() / "Videos/Captures/Recording #1.mp4"
    sample.parent.mkdir(parents=True, exist_ok=True)
    screenshot = Path.home() / "Pictures/Screenshots/2026-12/Screenshot #1.png"
    screenshot.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                    "color=c=red:s=320x180:r=10:d=12", "-vf",
                    r"drawbox=color=blue:t=fill:enable=gte(t\,6)",
                    "-c:v", "libx264", "-preset", "ultrafast", sample], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                    "color=c=lime:s=320x180", "-frames:v", "1", screenshot], check=True)

    def preview_pixel(y, channel):
        rect = wait_for(geometry, "library")
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        _, size, _, rgb = ppm.split(b"\n", 3)
        width = int(size.split()[0])
        offset = (int(rect["y"] + y) * width + int(rect["x"] + rect["width"] / 2)) * 3
        pixel = rgb[offset:offset + 3]
        return pixel[channel] > 210 and sum(pixel) < 300

    def popup_pixels(rect, *, edge=False):
        x = int(rect["x"] + rect["width"] / 2) - 56
        bottom = int(rect["y"] + rect["height"])
        region = f"{x},{bottom - 8} 112x8" if edge else f"{x},{bottom + 22} 112x24"
        return subprocess.check_output(["grim", "-g", region, "-t", "ppm", "-"], timeout=4)

    for x in (90, 245):
        capture_click(x, 337)
        wait_for(lambda: geometry() != panel, "filtered library")
        assert cli("status")["buffering"], "library stopped replay"
        library = wait_for(geometry, "library grid")
        channel = 0 if x == 90 else 1
        wait_for(lambda: preview_pixel(144, channel), "decoded thumbnail")
        click(library["width"] / 2, library["height"] - 144)
        wait_for(lambda: preview_pixel(260, channel), "in-folder preview")
        if x == 90:
            click(233, 40)  # Pause
            click(585, 40)  # Seek into the blue half
            wait_for(lambda: preview_pixel(260, 2), "video seek")
            click(library["width"] - 80, 40)
            wait_for(lambda: b"text/uri-list" in subprocess.run(
                ["wl-paste", "--list-types"], capture_output=True, timeout=3
            ).stdout, "native file selection in preview")
            time.sleep(0.25)
            assert geometry() == library, "copy popup resized the library"
            subprocess.run(["wl-copy", "--clear"], check=True)
            shortcut("ESC")
        else:
            click(40, library["height"] - 38)
        wait_for(lambda: preview_pixel(144, channel) and not preview_pixel(260, channel),
                 "back to thumbnails")
        assert geometry() == library and cli("status")["buffering"]
        if x == 90:
            time.sleep(0.2)  # Let the viewer popup finish fading out before sampling the grid.
            before = popup_pixels(library)
            panel_edge = popup_pixels(library, edge=True)
            click(library["width"] - 83, library["height"] - 223)
            wait_for(lambda: b"text/uri-list" in subprocess.run(
                ["wl-paste", "--list-types"], capture_output=True, timeout=3
            ).stdout, "native file selection")
            time.sleep(0.25)
            assert geometry() == library, "copy popup resized the library"
            assert popup_pixels(library, edge=True) == panel_edge, "slide covered the panel edge"
            assert popup_pixels(library) != before, "missing copy popup below the library"
            wait_for(lambda: popup_pixels(library) == before, "copy popup dismissal")
            assert geometry() == library, "popup dismissal resized the library"
        shortcut("ESC")
        wait_for(lambda: geometry() == panel, "home after library")
    print("PASS  Compact home, microphone, both libraries and combined capture settings")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: cli("status")["replay"] and not geometry(), "buffering")

    copied = subprocess.check_output(
        ["wl-paste", "--no-newline", "--type", "text/uri-list"], timeout=3
    )
    assert copied.decode().splitlines() == [sample.as_uri()], copied
    shortcut("LEFTMETA", "G")
    wait_for(lambda: geometry() == panel, "reopen for Trash")
    for x, path, channel in [(90, sample, 0), (245, screenshot, 1)]:
        capture_click(x, 337)
        wait_for(lambda: preview_pixel(144, channel), "thumbnail before Trash")
        library = wait_for(geometry, "library grid")
        y = 144
        if path == sample:
            click(library["width"] / 2, library["height"] - y)
            wait_for(lambda: preview_pixel(260, channel), "playing preview before Trash")
            y = 260
        click(library["width"] / 2, library["height"] - y, "BTN_RIGHT")
        time.sleep(0.15)
        shortcut("DOWN")
        shortcut("ENTER")
        trashed = Path(os.environ["XDG_DATA_HOME"]) / "Trash/files" / path.name
        wait_for(lambda: not path.exists() and trashed.exists(), f"Trash {path.name}")
        wait_for(lambda: not preview_pixel(144, channel), "empty gallery after Trash")
        time.sleep(0.3)
        click(library["width"] / 2 + 72, -42)  # Undo on the backdrop below the panel
        wait_for(lambda: path.exists() and not trashed.exists(), f"Undo {path.name}")
        wait_for(lambda: preview_pixel(144, channel), "restored thumbnail")
        assert geometry() == library
        click(library["width"] / 2, library["height"] - 144, "BTN_RIGHT")
        time.sleep(0.15)
        shortcut("DOWN")
        shortcut("ENTER")
        wait_for(lambda: not path.exists() and trashed.exists(), f"Trash again {path.name}")
        wait_for(lambda: not preview_pixel(144, channel), "empty after second Trash")
        shortcut("ESC")
        wait_for(lambda: geometry() == panel, "home from empty gallery")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "close after Trash")
    print("PASS  Trash and Undo from video preview and screenshot grid")
    (gate / "wl-copy").unlink()
    print("PASS  Native video clipboard after closing Media")

    # Hold the final mux so the grid must show work before there is an MP4.
    mux = gate / "ffmpeg"
    mux.write_text("""#!/usr/bin/env python3
import os, sys, time
from pathlib import Path
gate = Path(__file__).parent
if "mp4" in sys.argv:
    (gate / "muxing").touch()
    for _ in range(400):
        if (gate / "publish").exists():
            break
        time.sleep(0.05)
os.execv("/usr/bin/ffmpeg", sys.argv)
""")
    mux.chmod(0o700)
    requested = time.time()
    shortcut("LEFTMETA", "LEFTALT", "G")
    wait_for((gate / "muxing").exists, "blocked replay export")
    assert cli("status")["saving"] == 1
    shortcut("LEFTMETA", "G")
    wait_for(lambda: geometry() == panel, "open during export")
    capture_click(90, 337)
    library = wait_for(lambda: geometry() if geometry() != panel else None, "pending video")
    time.sleep(0.3)
    assert not list((Path.home() / "Videos/Captures").glob("*.mp4"))
    def has_text(x, y, w, h):
        region = f"{int(library['x'] + x)},{int(library['y'] + y)} {w}x{h}"
        data = subprocess.check_output(["grim", "-g", region, "-t", "ppm", "-"], timeout=4)
        return max(data.split(b"\n", 3)[3][1::3]) > 150

    assert has_text(library["width"] / 2 - 14, 124, 28, 28), "missing save spinner"
    below = popup_pixels(library)
    (gate / "publish").touch()
    wait_for(lambda: cli("status")["saving"] == 0, "finished replay export")
    wait_for(lambda: preview_pixel(144, 0), "automatic loading card replacement")
    assert geometry() == library
    wait_for(lambda: popup_pixels(library) != below, "save popup below Captures")
    saved, = (Path.home() / "Videos/Captures").glob("*.mp4")
    assert saved.stat().st_mtime < requested, "export lost the recorded timestamp"
    def green_badge(column):
        x = int(library["x"] + 30 + column * 288)
        y = int(library["y"] + 86)
        data = subprocess.check_output(["grim", "-g", f"{x},{y} 40x26", "-t", "ppm", "-"], timeout=4)
        rgb = data.split(b"\n", 3)[3]
        return sum(g > 190 and g - r > 90 and b > 110
                   for r, g, b in zip(rgb[::3], rgb[1::3], rgb[2::3])) > 120

    wait_for(lambda: green_badge(0), "green New badge on video")
    shortcut("ESC")
    wait_for(lambda: geometry() == panel, "home after export")
    time.sleep(0.3)
    capture_click(90, 337)
    wait_for(lambda: preview_pixel(144, 0), "reopen Captures after the save notification")
    assert not has_text(30, 86, 36, 26), "New badge survived a second visit"
    shortcut("ESC")
    wait_for(lambda: geometry() == panel, "home before checking new screenshots")
    for i in range(3):
        shutil.copyfile(trashed, screenshot.with_name(f"fresh-{i}.png"))
    capture_click(245, 337)
    wait_for(lambda: geometry() == library, "new screenshots")
    wait_for(lambda: all(green_badge(i) for i in range(3)), "green badges on all new screenshots")
    shortcut("ESC")
    wait_for(lambda: geometry() == panel, "home after screenshots")
    capture_click(245, 337)
    wait_for(lambda: geometry() == library, "reopened screenshots")
    time.sleep(1.1)
    assert not any(green_badge(i) for i in range(3)), "screenshots still marked on second visit"
    print("PASS  Green badges and independent screenshot history")
    shortcut("ESC")
    wait_for(lambda: geometry() == panel, "return for Save replay")
    (gate / "muxing").unlink()
    (gate / "publish").unlink()
    before_save = popup_pixels(panel)
    capture_click(60, 185)
    wait_for(lambda: popup_pixels(panel) != before_save, "Saving before publication")
    wait_for((gate / "muxing").exists, "second gated replay")
    time.sleep(0.25)
    progress = popup_pixels(panel)
    assert progress != before_save and geometry() == panel
    (gate / "publish").touch()
    wait_for(lambda: not cli("status")["saving"], "finish second replay")
    time.sleep(0.3)
    assert popup_pixels(panel) not in (before_save, progress), "missing replay result"
    mux.rename(gate / "held-ffmpeg")
    print("PASS  Immediate Save replay feedback followed by result")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "dismiss after publishing")
    print("PASS  In-flight replay appears in Captures without reopening")

    # Clear the earlier UI exercise so only the target scene enters these clips.
    subprocess.run(["kanso-media", "lock"], check=True)
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "rearm before clip test")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry() and cli("status")["replay"], "buffer target scene")
    # Cover the original window completely. Each save includes new footage.
    cover = start("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", "Cover", "sleep", "160")
    if full:
        wait_for(lambda: len([v for v in call(control, "window-rules/list-views")
                              if v["app-id"] == "foot"]) == 2, "two sources")
        ids = {v["title"]: v["id"] for v in call(control, "window-rules/list-views")}
        # The middle of the display export is red. A window export must
        # freeze blue across that same interval, even after rolling over.
        time.sleep(17)
        call(control, "window-rules/focus-view", id=ids["Target"])
        time.sleep(35)
        call(control, "window-rules/focus-view", id=ids["Cover"])
        time.sleep(13)
    else:
        time.sleep(3)
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "held replay")
    held = wait_for(lambda: cli("status")["buffered_seconds"], "continuous replay")
    low, high = (59.9, 60) if full else (2, 5)
    assert low <= held <= high, held
    export("ee0000" if full else "0000ee")
    capture_click(176, 247)
    wait_for(lambda: not cli("--check")["desktop"], "current window only")
    export("0000ee")
    assert geometry() == panel, "save message moved the capture controls"
    capture_click(110, 247)  # Restore desktop for the next save
    wait_for(lambda: cli("--check")["desktop"], "saved desktop preference")
    export("ee0000" if full else "0000ee")
    latest = cli("status")["held_seconds"]
    assert latest == 60 if full else latest > held, "replay stopped between exports"

    buffer = runtime / "kanso-media"
    assert any(buffer.rglob("*.mkv"))
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "resume before source loss")
    time.sleep(0.5)
    cover.terminate()
    cover.wait(timeout=3)
    target_process.terminate()
    target_process.wait(timeout=3)
    time.sleep(3)
    wait_for(lambda: cli("status")["replay"], "automatic recovery after window loss")
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "recovered replay")
    wait_for(lambda: (cli("status")["buffered_seconds"] or 0) >= held, "retained display history")
    print("PASS  Automatic recovery after window loss")
    subprocess.run(["kanso-media", "lock"], check=True, timeout=6)
    wait_for(lambda: not any(buffer.rglob("*")), "discarded replay files")
    time.sleep(2.2)  # Wait through automatic discovery after lock.
    status = cli("status")
    assert not (status["visible"] or status["replay"] or status["held_seconds"]), status
    assert cli("--check")["desktop"], "lock reset the Include desktop preference"
    print("PASS  Both replay sources, saved desktop choice and lock cleanup")

    # Keep the controls mapped while checking the actual encoded
    # corner across timer ticks and a pause/resume on a uniform blue display.
    # Hide the terminal's white caret in the top-left pixel check.
    start("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", "Desktop",
          "sh", "-c", r"printf '\033[?25l'; exec sleep 60")
    wait_for(lambda: geometry("foot"), "fullscreen desktop target")
    time.sleep(0.5)
    directory = Path.home() / "Videos/Captures"
    before = set(directory.glob("*.mp4"))
    shortcut("LEFTMETA", "G")
    home = wait_for(geometry, "home before pinning")
    time.sleep(0.3)
    click(230, home["height"] - 34)
    wait_for(lambda: geometry("kanso-media-performance"), "pin performance")
    assert not cli("--check")["close_on_record"]
    capture_click(100, 115)
    wait_for(lambda: cli("status")["recording"], "Record from home")
    wait_for(lambda: cli("status")["recording"][0] >= 1, "recording advances under panel")
    assert geometry() == home and not geometry("kanso-media-recording")
    # Hold the recording beyond the normal five-second popup timeout.
    (gate / "muxing").unlink()
    (gate / "publish").unlink()
    (gate / "held-ffmpeg").rename(mux)
    idle_pixels = popup_pixels(home)
    capture_click(100, 115)
    wait_for(lambda: popup_pixels(home) != idle_pixels, "immediate Stop feedback")
    wait_for((gate / "muxing").exists, "blocked recording export")
    time.sleep(0.3)
    progress = popup_pixels(home)
    assert progress != idle_pixels and cli("status")["recording"] is None
    time.sleep(5)
    assert popup_pixels(home) == progress, "saving notice expired before export finished"
    assert set(directory.glob("*.mp4")) == before
    (gate / "publish").touch()
    visible_clip, = wait_for(lambda: set(directory.glob("*.mp4")) - before, "Stop from home")
    mux.unlink()
    time.sleep(0.3)
    assert popup_pixels(home) not in (progress, idle_pixels), "missing recording result"
    print("PASS  Stop feedback survives long exports and is replaced by the result")
    assert geometry() == home
    check_clip_pixels = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", visible_clip, "-vf", "crop=16:16",
        "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
    ], timeout=10)
    assert check_clip_pixels and min(check_clip_pixels[2::3]) > 180, "Media in recording"
    print("PASS  Record stays open by default with clean desktop footage")
    before.add(visible_clip)
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "dismiss while pinned")
    for action in ("record", "pause", "pause"):
        subprocess.run(["kanso-media", action], check=True, timeout=6)
        time.sleep(1.3)
        assert cli("status")["recording"] is not None
        rec = geometry("kanso-media-recording")
        assert rec, action
        assert geometry("kanso-media-performance"), "performance hidden during recording"
        # Verify the timer and controls are painted on the physical output.
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        _, size, _, rgb = ppm.split(b"\n", 3)
        width = int(size.split()[0])
        left, top = int(rec["x"]), int(rec["y"])
        reds = b"".join(rgb[(y * width + left) * 3:(y * width + left + int(rec["width"])) * 3:3]
                        for y in range(top, top + int(rec["height"])))
        assert max(reds) > 150, ("recording controls invisible", action)
    subprocess.run(["kanso-media", "record"], check=True, timeout=6)
    path, = wait_for(lambda: set(directory.glob("*.mp4")) - before, "desktop recording")
    corner = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", path, "-vf", "crop=320:120:iw-320:0",
        "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
    ], timeout=20)
    # A uniformly black frame contains no overlay. Require blue footage as well.
    frame_size = 320 * 120 * 3
    assert corner and len(corner) % frame_size == 0
    blue_frames = 0
    for offset in range(0, len(corner), frame_size):
        frame = corner[offset:offset + frame_size]
        if max(frame) < 16:
            continue
        assert min(frame[2::3]) > 180 and max(frame[::3]) < 50, (
            "overlay in recording", offset // frame_size, min(frame[2::3]), max(frame[::3]))
        blue_frames += 1
    assert blue_frames > 30, blue_frames
    pin_pixels = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", path, "-vf", "crop=280:52:0:0",
        "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
    ], timeout=20)
    assert pin_pixels and max(pin_pixels[::3]) < 50, "pinned telemetry in recording"
    print("PASS  Desktop recording excludes both pinned telemetry and recording controls")

    # Window-only capture still has the floating controls.
    shortcut("LEFTMETA", "G")
    panel = wait_for(geometry, "capture settings")
    time.sleep(0.3)
    capture_click(176, 247)
    wait_for(lambda: not cli("--check")["desktop"], "window-only recording")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "dismiss settings")
    assert not geometry("kanso-media-recording")
    subprocess.run(["kanso-media", "record"], check=True, timeout=6)
    rec = wait_for(lambda: geometry("kanso-media-recording"), "recording indicator")
    assert rec["width"] > 0 and rec["height"] > 0, rec

    def sample_dot_red():
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        _, size, _, rgb = ppm.split(b"\n", 3)
        width, _ = map(int, size.split())
        # Sample the red dot area on the left side of the floating recording pill.
        best = 0
        for dy in range(max(0, int(rec["height"] // 2 - 7)), min(int(rec["height"]), int(rec["height"] // 2 + 8))):
            for dx in range(8, min(int(rec["width"]), 34)):
                idx = ((int(rec["y"]) + dy) * width + (int(rec["x"]) + dx)) * 3
                r, g, b = rgb[idx], rgb[idx + 1], rgb[idx + 2]
                best = max(best, r - max(g, b))
        return best

    samples = []
    for _ in range(4):
        samples.append(sample_dot_red())
        time.sleep(0.32)
    assert max(samples) > 40, ("recording dot not red", samples)
    assert max(samples) - min(samples) > 20, ("recording dot did not blink", samples)

    # Opening Super+G hides the floating indicator; closing restores it.
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "Super+G during recording")
    wait_for(lambda: not geometry("kanso-media-recording"), "indicator hidden while panel open")
    shortcut("LEFTMETA", "G")
    wait_for(lambda: not geometry(), "dismiss during recording")
    wait_for(lambda: geometry("kanso-media-recording"), "indicator restored after panel close")

    # Stopping via lock hides the indicator cleanly.
    subprocess.run(["kanso-media", "lock"], check=True, timeout=6)
    wait_for(lambda: not geometry("kanso-media-recording"), "indicator hidden on stop")
    print("PASS  Floating red blinking recording widget lifecycle")


def stress(control, runtime, stack):
    """Rotate 20 real toplevels at 1080p60, then redact the recording."""
    def launch(*args):
        proc = subprocess.Popen(args, stderr=subprocess.DEVNULL)
        stack.callback(proc.wait, timeout=4)
        stack.callback(proc.terminate)
        return proc

    def views():
        return call(control, "window-rules/list-views")

    def panel():
        return next((v["geometry"] for v in views() if v["app-id"] == "kanso-media" and v["mapped"]), None)

    def command(action):
        subprocess.run(["kanso-media", action], check=True, timeout=5)

    def focus(index):
        call(control, "window-rules/focus-view", id=ids[f"W{index}"])

    def memory(pid):
        status = Path(f"/proc/{pid}/status")
        try:
            return int(status.read_text().split("VmRSS:")[1].split()[0])
        except (OSError, IndexError):
            return 0

    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/media.json"
    config.write_text(json.dumps(dict(quality=2, desktop=True, replay_enabled=True)))
    launch("pipewire")
    wait_for((runtime / "pipewire-0").is_socket, "private graph")
    launch("pipewire-pulse")
    launch("wireplumber", "-p", "policy")
    wait_for((runtime / "pulse/native").is_socket, "private pulse server")
    subprocess.run(["pactl", "load-module", "module-null-sink", "sink_name=stress"], check=True)
    wait_for(lambda: subprocess.check_output(["pactl", "get-default-sink"]).strip() == b"stress", "null sink")
    for i in range(20):
        color = "ee0000" if not i else "0000ee"
        launch("pacat", "--playback", "--raw", f"--client-name=stress{i}", "/dev/zero")
        launch("foot", "-a", f"stress{i}", "-T", f"W{i}", "-o", f"colors-dark.background={color}", "sleep", "120")
    wait_for(lambda: len([v for v in views() if v["app-id"].startswith("stress")]) == 20, "20 windows")
    ids = {v["title"]: v["id"] for v in views() if v["app-id"].startswith("stress")}
    focus(0)
    daemon = launch("kanso-media-daemon")
    wait_for((runtime / "kanso-media.sock").is_socket, "daemon")
    wait_for(lambda: cli("status")["replay"], "replay")
    command("record")
    wait_for(lambda: cli("status")["recording"], "recording")
    time.sleep(1.5)
    peak = encoders = monitors = 0
    start = time.monotonic()
    for n in range(100):
        focus(1 + n % 19)
        time.sleep(0.09)
        children = Path(f"/proc/{daemon.pid}/task")
        pids = set()
        for listing in children.glob("*/children"):
            try:
                pids.update(listing.read_text().split())
            except OSError:
                pass
        peak = max(peak, memory(daemon.pid) + sum(map(memory, pids)))
        video = audio = 0
        for pid in pids:
            try:
                args = Path(f"/proc/{pid}/cmdline").read_bytes()
                video += b"kanso-media-capture\0window\0" in args or b"kanso-media-capture\0output\0" in args
                audio += b"--monitor-stream=" in args
            except OSError:
                pass
        encoders = max(encoders, video)
        monitors = max(monitors, audio)
    print(f"100 switches in {time.monotonic()-start:.2f}s, peak sampled RSS {peak/1024:.1f} MiB, {encoders} video encoders, {monitors} isolated audio streams")
    assert encoders == 2 and monitors == 4 and peak < 1024 * 1024
    focus(0)
    time.sleep(1.5)
    command("toggle")
    wait_for(lambda: cli("status")["held_seconds"], "flushed recording and current window")
    box = wait_for(panel, "recording controls")
    call(control, "stipc/move_cursor", x=int(box["x"] + (box["width"] - 500) / 2 + 176), y=int(box["y"] + 247))
    time.sleep(0.15)
    call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait_for(lambda: not cli("--check")["desktop"], "retroactive restriction")
    command("toggle")
    wait_for(lambda: not panel(), "resume")
    focus(1)
    time.sleep(1.5)
    then = time.monotonic()
    command("record")
    folder = Path.home() / "Videos/Captures"
    while not (files := list(folder.glob("*.mp4"))):
        time.sleep(0.1)
        assert time.monotonic()-then < 60, cli("status")
    print(f"Export took {time.monotonic()-then:.2f}s")
    path, = files
    pixels = subprocess.check_output(["ffmpeg", "-v", "error", "-i", path, "-vf",
                                      "crop=2:2", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"], timeout=30)
    frames = list(zip(pixels[::12], pixels[1::12], pixels[2::12]))
    assert len(frames) >= 60 * 12, len(frames)
    assert all(r > 180 and b < 32 for r, g, b in frames), (frames[:3], frames[-3:])
    print(f"PASS  All {len(frames)} decoded frames safe at 1080p60")
    command("lock")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--full", action="store_true", help="buffer 65 seconds and verify the last minute")
    parser.add_argument("--regions", action="store_true")
    parser.add_argument("--policy", action="store_true")
    parser.add_argument("--stress", action="store_true")
    args = parser.parse_args()
    if not os.environ.get("KANSO_ISOLATED_SESSION"):
        raise SystemExit("Run with scripts/run-isolated-session.py")
    debug = Path(os.environ.get("CARGO_TARGET_DIR", APP / "target")).resolve() / "debug"
    (debug / "kanso-media").resolve(strict=True)
    (APP / "capture/kanso-media-capture").resolve(strict=True)
    os.environ["PATH"] = f"{debug}:{APP}/capture:{os.environ['PATH']}"
    bindings = [line for line in (SKEL / "wayfire.ini").read_text().splitlines()
                if "_media_overlay =" in line or "_media_save =" in line]
    commands = "\n[command]\n" + "\n".join(bindings) + "\n"
    blur = (SKEL / "wayfire.ini").read_text().split("[blur]")[1].split("\n[")[0]
    os.environ["WAYFIRE_PLUGIN_PATH"] = str(APP / "performance")
    with wayfire_session(extra_plugins="ext-toplevel command blur kanso-media-performance",
                        extra_config=commands + "\n[blur]" + blur) as session:
        runtime, display, control, socket = session
        os.environ.update(WAYLAND_DISPLAY=display, WAYFIRE_SOCKET=str(socket),
                          GDK_BACKEND="wayland", GIO_USE_VFS="local")
        config = Path(os.environ["XDG_CONFIG_HOME"])
        for folder in ("kanso", "gtk-3.0"):
            shutil.copytree(SKEL / folder, config / folder)
        (config / "wayfire.ini").write_text(commands)
        (Path.home() / ".config").symlink_to(config)
        with ExitStack() as stack:
            if args.stress:
                stress(control, runtime, stack)
            else:
                exercise(control, runtime, args.full, stack, args.policy, args.regions)


if __name__ == "__main__":
    main()
