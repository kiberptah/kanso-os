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
        rect = next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app), None)
        if rect and app == "kanso-media":
            # Controls are relative to the raised panel, excluding its shadow.
            margin = 36
            rect = dict(x=rect["x"] + margin, y=rect["y"] + margin,
                        width=rect["width"] - 2 * margin, height=rect["height"] - 2 * margin)
        return rect

    def check_acrylic(tint=True, blur=True):
        # Check the composited pixels. An input hole in a misordered
        # backdrop would let every click test pass through a blurred panel.
        panel = wait_for(geometry, "panel above acrylic")
        target = geometry("foot")
        ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], timeout=4)
        _, size, _, rgb = ppm.split(b"\n", 3)
        width, _ = map(int, size.split())

        def row(x, y, count):
            start = (int(y) * width + int(x)) * 3
            return rgb[start:start + count * 3:3]

        # Tint reduces the contrast of the red window against the desktop.
        # Blur smooths the transition even on a fully transparent surface.
        edge = row(target["x"] - 64, target["y"] + 100, 128)
        span = max(edge) - min(edge)
        step = max(abs(a - b) for a, b in zip(edge, edge[1:]))
        assert span > 50 and (span < 105 if tint else span > 180), (tint, span)
        assert (step < span / 4 if blur else step > span / 2), (blur, span, step)
        if not tint and not blur:
            # The desktop must stay untouched right up to the flat panel.
            y = panel["y"] + 150
            assert row(panel["x"] - 32, y, 32) == row(panel["x"] - 64, y, 32), "shadow or halo"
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
    assert not geometry() and not geometry("kanso-media-shade")
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "Super+G while discovering")
    wait_for((gate / "started").exists, "slow source probe")
    wait_for(lambda: geometry("kanso-media-shade"), "default shaded backdrop")
    check_acrylic()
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
        check_acrylic()
        panel = geometry()
        x = int(panel["x"]) - 10 if i else 30
        call(control, "stipc/move_cursor", x=x, y=int(panel["y"]) + 50)
        time.sleep(0.06)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        wait_for(lambda: not geometry() and not geometry("kanso-media-shade"), "outside click")
    print("PASS  Acrylic edge blur and panel contrast from first paint through repeated opens")
    shortcut("LEFTMETA", "G")
    panel = wait_for(geometry, "Super+G")
    assert not cli("status")["replay"] and not cli("--check")["desktop"]
    for x in (320, 450, 580, 710, 190):
        click(x, panel["height"] - 42)
        time.sleep(0.22)
        assert geometry() == panel, "category switch changed panel geometry"
    click(panel["width"] - 160, panel["height"] - 240)
    wait_for((gate / "muted").exists, "microphone tile on Capture")
    # Toggle each effect with the other one both on and off.
    click(panel["width"] - 86, panel["height"] - 42)  # Settings
    time.sleep(0.22)
    assert geometry() == panel, "settings subpage changed panel geometry"
    for offset, tint, blur in ((178, False, True), (64, False, False),
                               (178, True, False), (64, True, True)):
        click(panel["width"] - offset, panel["height"] - 284)
        expected = {"tint": tint, "blur": blur}
        wait_for(lambda: cli("--check")["background"] == expected, str(expected))
        surface = "kanso-media-shade" if blur else "kanso-media-backdrop"
        wait_for(lambda: geometry(surface), surface)
        check_acrylic(tint, blur)
    click(panel["width"] - 56, 42)  # Done
    time.sleep(0.22)
    assert geometry() == panel, "home geometry changed after effects"
    print("PASS  Background choices, immediate remapping and persistence")
    click(panel["width"] - 95, 122)  # Set up instant replay
    time.sleep(0.22)
    assert geometry() == panel, "enable subpage changed panel geometry"
    click(panel["width"] - 105, 42)  # Enable and close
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
    click(panel["width"] - 250, panel["height"] - 322)  # Include desktop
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
