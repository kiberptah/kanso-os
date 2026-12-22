#!/usr/bin/env python3
"""Test the Kanso Media app and desktop audio paths on a private null sink.

scripts/run-isolated-session.py -- python3 apps/kanso-media/tests/audio.py
"""

from array import array
from contextlib import ExitStack
import cmath
import json
import math
import os
from pathlib import Path
import select
import subprocess
import time


RATE = 48_000
BLOCK = RATE // 4  # 250 ms contains a whole number of cycles for both signals.
SINK = "kanso_media_test"


def wait_for(predicate):
    end = time.monotonic() + 5
    while time.monotonic() < end:
        if result := predicate():
            return result
        time.sleep(0.02)
    raise TimeoutError(f"Timed out waiting for {predicate}")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def pulse(*args):
    return subprocess.check_output(["pactl", *args], text=True, timeout=5).strip()


def readers_ready():
    streams = json.loads(pulse("-f", "json", "list", "sink-inputs"))
    indices = {s["properties"]["application.name"]: s["index"] for s in streams}
    if "Game" in indices and "Music" in indices:
        return indices["Game"]


def amplitudes(data):
    # Project one stereo channel onto each synthesized frequency.
    samples = array("h", data)[::2]
    return [round(2 * abs(sum(
        value * cmath.exp(-1j * math.tau * hz * i / RATE)
        for i, value in enumerate(samples)
    )) / BLOCK) for hz in (440, 880)]


def read_block(process):
    data = bytearray()
    while len(data) < 4 * BLOCK:
        if not select.select([process.stdout], [], [], 3)[0]:
            raise TimeoutError("No audio from parec")
        chunk = os.read(process.stdout.fileno(), 4 * BLOCK - len(data))
        if not chunk:
            raise RuntimeError("parec exited before the next block")
        data.extend(chunk)
    return amplitudes(data)


def test_audio(runtime, cleanup):
    def start(*args, output=False):
        process = subprocess.Popen(args, stdout=subprocess.PIPE if output else subprocess.DEVNULL)
        cleanup.callback(stop, process)
        if output:
            cleanup.callback(process.stdout.close)
        return process

    start("pipewire")
    wait_for((runtime / "pipewire-0").is_socket)
    start("pipewire-pulse")
    # Use policy only, without hardware discovery or access to real devices.
    start("wireplumber", "-p", "policy")
    wait_for((runtime / "pulse/native").is_socket)
    pulse("load-module", "module-null-sink", f"sink_name={SINK}")
    pulse("set-default-sink", SINK)
    wait_for(lambda: pulse("get-default-sink") == SINK)
    pcm = ["--raw", "--format=s16le", f"--rate={RATE}", "--channels=2", "--latency-msec=40"]

    def play(name, hz):
        path = runtime / f"{name}.raw"
        second = array("h", (
            round(10_000 * math.sin(math.tau * hz * i / RATE))
            for i in range(RATE) for _ in range(2)
        ))
        path.write_bytes(second.tobytes() * 30)
        return start("pacat", "--playback", f"--device={SINK}", f"--client-name={name}", *pcm, path)

    game = play("Game", 440)
    music = play("Music", 880)
    index = wait_for(readers_ready)
    record = ["parec", *pcm, "--client-name=Kanso Media", "--device", "@DEFAULT_MONITOR@"]
    isolate = [*record, "--property=node.dont-fallback=true", "--property=node.dont-reconnect=true",
               "--property=node.dont-move=true", f"--monitor-stream={index}"]
    mix = start(*record, output=True)
    wait_for(lambda: min(read_block(mix)) > 8_000)
    stop(mix)
    app = start(*isolate, output=True)
    read_block(app)  # Let the graph transition to the newly created stream.
    game_level, music_level = read_block(app)
    if game_level < 8_000 or music_level > 100:
        raise AssertionError(f"App capture levels were game={game_level}, music={music_level}")

    # Without the three node properties, a lost stream can quietly become the full mix.
    stop(game)
    app.communicate(timeout=3)
    if app.returncode == 0:
        raise AssertionError("Recorder failed to signal loss of the active stream")
    stale = start(*isolate, output=True)
    data, _ = stale.communicate(timeout=3)
    if data or stale.returncode == 0 or music.poll() is not None:
        raise AssertionError("A stale stream must fail closed while other audio is playing")
    print("Verified system mix, app-only audio, disconnect and stale stream.")


if __name__ == "__main__":
    private = os.environ.get("KANSO_ISOLATED_SESSION")
    if not private or private != os.environ.get("XDG_RUNTIME_DIR"):
        raise SystemExit("Run with scripts/run-isolated-session.py")
    with ExitStack() as cleanup:
        test_audio(Path(private), cleanup)
