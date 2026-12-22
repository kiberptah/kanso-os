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
    def start(*args):
        child = subprocess.Popen(args)
        stack.callback(child.wait, timeout=3)
        stack.callback(child.terminate)

    def geometry(app="kanso-media"):
        return next((v["geometry"] for v in call(control, "window-rules/list-views")
                     if v["mapped"] and v["app-id"] == app), None)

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
    start("kanso-media", "daemon")
    wait_for((runtime / "kanso-media.sock").is_socket, "Media daemon")
    shortcut("LEFTMETA", "G")
    panel = wait_for(geometry, "Super+G")
    assert not cli("status")["replay"] and not cli("--check")["desktop"]
    click(175, 240)  # Set up instant replay
    wait_for(lambda: (rect := geometry()) and rect["width"] < panel["width"], "enable prompt")
    click(240, 40)  # Enable and close
    wait_for(lambda: cli("status")["replay"] and not geometry(), "buffering")

    # Cover the original window completely. Both saves use the same held interval.
    start("foot", "-F", "-o", "colors-dark.background=0000ee", "-T", "Cover", "sleep", "160")
    time.sleep(65 if full else 3)
    shortcut("LEFTMETA", "G")
    wait_for(geometry, "held replay")
    held = cli("status")["held_seconds"]
    low, high = (59.9, 60) if full else (2, 5)
    assert low <= held <= high, held
    export("ee0000")
    click(35, 144)  # Include desktop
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
    with wayfire_session(extra_plugins="ext-toplevel command", extra_config=commands) as session:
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
