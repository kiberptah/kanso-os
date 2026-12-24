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


def exercise(control, runtime, full, stack):
    def start(*args, **kwargs):
        child = subprocess.Popen(args, **kwargs)
        stack.callback(child.wait, timeout=3)
        stack.callback(child.terminate)

    def geometry(app="kanso-media"):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app), None)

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
        edge = row(target["x"] - 64, target["y"] + 100, 128)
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

    def click(x, bottom):
        rect = wait_for(geometry, "overlay")
        call(control, "stipc/move_cursor", x=int(rect["x"] + x),
             y=int(rect["y"] + rect["height"] - bottom))
        time.sleep(0.06)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")

    def export(color):
        directory = Path.home() / "Videos/Captures"
        before = set(directory.glob("*.mp4"))
        shortcut("LEFTMETA", "LEFTALT", "G")
        deadline = time.monotonic() + 30
        while not (saved := set(directory.glob("*.mp4")) - before):
            assert time.monotonic() < deadline, ("export timed out", cli("status"))
            time.sleep(0.1)
        path, = saved
        check_clip(path, held, color)

    start("foot", "-o", "colors-dark.background=ee0000", "-T", "Target", "sleep", "160")
    wait_for(lambda: geometry("foot"), "red target")
    # Stall a real discovery step until the panel opens and dismisses.
    # A synchronous probe or a stale response will fail this sequence.
    gate = runtime / "gate"
    gate.mkdir()
    probe = gate / "pactl"
    probe.write_text("""#!/usr/bin/env python3
import os, time
from pathlib import Path
gate = Path(__file__).parent
(gate / 'started').touch()
for _ in range(400):
    if (gate / 'release').exists():
        break
    time.sleep(0.02)
(gate / 'finished').touch()
print('[]')
""")
    probe.chmod(0o700)
    volume = gate / "kanso-volume"
    volume.write_text("""#!/usr/bin/env python3
import json, sys
from pathlib import Path
muted = Path(__file__).with_name("muted")
if sys.argv[1:] == ["mic-mute", "toggle"]:
    muted.touch()
elif sys.argv[1:] == ["list", "--json"]:
    print(json.dumps(dict(connected=True, default_mic=dict(available=True, description="Test", muted=muted.exists()))))
else:
    sys.exit(1)
""")
    volume.chmod(0o700)
    start("kanso-media", "daemon", env=dict(os.environ, PATH=f"{gate}:{os.environ['PATH']}"))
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
    assert not cli("status")["replay"] and not cli("--check")["desktop"]
    for x in (320, 450, 580, 710, 190):
        click(x, panel["height"] - 42)
        time.sleep(0.22)
        assert geometry() == panel, "category switch changed panel geometry"
    click(496, panel["height"] - 372)
    wait_for((gate / "muted").exists, "microphone toggle on Capture")
    click(panel["width"] - 86, panel["height"] - 42)  # Settings
    time.sleep(0.22)
    assert geometry() == panel, "settings subpage changed panel geometry"
    click(panel["width"] - 56, 42)  # Done
    time.sleep(0.22)
    assert geometry() == panel, "home geometry changed after settings"
    print("PASS  Stable geometry across tabs and Settings")
    click(panel["width"] - 160, 132)  # Enable replay (immediate, no submenu)
    wait_for(lambda: cli("status")["replay"] and not geometry(), "buffering")

    # Cover the original window completely. Both saves use the same held interval.
    start("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", "Cover", "sleep", "160")
    time.sleep(65 if full else 3)
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "held replay")
    held = wait_for(lambda: cli("status")["held_seconds"], "flushed replay")
    low, high = (59.9, 60) if full else (2, 5)
    assert low <= held <= high, held
    export("ee0000")
    click(320, panel["height"] - 42)  # Replay
    time.sleep(0.25)
    click(panel["width"] - 220, panel["height"] - 300)  # Include desktop
    wait_for(lambda: cli("--check")["desktop"], "saved desktop preference")
    export("0000ee")
    assert cli("status")["held_seconds"] == held, "replay advanced between exports"

    buffer = runtime / "kanso-media"
    assert any(buffer.rglob("*.mkv"))
    subprocess.run(["kanso-media", "lock"], check=True, timeout=6)
    wait_for(lambda: not any(buffer.rglob("*")), "discarded replay files")
    status = cli("status")
    assert not (status["visible"] or status["replay"] or status["held_seconds"]), status
    assert cli("--check")["desktop"], "lock reset the Include desktop preference"
    print("PASS  Both replay sources, saved desktop choice and lock cleanup")

    # Verify floating red blinking recording widget appears on record and hides on stop.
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


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--full", action="store_true", help="buffer 65 seconds and verify the last minute")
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
    with wayfire_session(extra_plugins="ext-toplevel command blur",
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
            exercise(control, runtime, args.full, stack)


if __name__ == "__main__":
    main()
