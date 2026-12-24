"""Compare replay settings on a synthetic 1080p OpenGL load. Requires SDL2 and nvidia-smi."""

import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP.parents[1]))
from scripts.tests.test_sfwbar_wayfire_session import wayfire_session


def descendants(pid):
    yield pid
    for path in Path(f"/proc/{pid}/task").glob("*/children"):
        try:
            for child in path.read_text().split():
                yield from descendants(int(child))
        except OSError:
            pass


def cpu_seconds(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return sum(map(int, fields[13:15])) / os.sysconf("SC_CLK_TCK")


def sample(runtime, capped, mode, daemon):
    time.sleep(2)
    # Include both encoders. Short-lived discovery probes may exit between samples.
    initial = {}
    if daemon:
        for pid in descendants(daemon.pid):
            try:
                initial[pid] = cpu_seconds(pid)
            except OSError:
                pass
    start = time.clock_gettime(time.CLOCK_MONOTONIC_RAW)
    gpu = []
    for _ in range(8 if capped else 10):
        time.sleep(0.53)
        values = subprocess.check_output([
            "nvidia-smi", "-i", "0", "--query-gpu=utilization.gpu,utilization.encoder",
            "--format=csv,noheader,nounits"], text=True, timeout=5)
        gpu.append(tuple(map(int, values.strip().split(","))))
    elapsed = time.clock_gettime(time.CLOCK_MONOTONIC_RAW) - start
    cpu = 0
    for pid, before in initial.items():
        try:
            cpu += cpu_seconds(pid) - before
        except OSError:
            pass
    lines = (runtime / "frames").read_text().splitlines()
    stamps = [float(x) for x in lines if float(x) > start]
    times = sorted(1000 * (y - x) for x, y in zip(stamps, stamps[1:]))
    assert len(times) > 100, "Insufficient frames"
    if daemon:
        paths = {p.parent for p in (runtime / "kanso-media").rglob("*.mkv") if p.stat().st_size}
        assert daemon.poll() is None and len(paths) == 2, "Expected both replay streams"
    print(json.dumps(dict(cap=capped, mode=mode, fps=round(1000 / statistics.mean(times), 2),
                          p99_ms=round(times[int(.99 * len(times))], 2),
                          media_cpu_cores=round(cpu / elapsed, 3),
                          gpu_percent=statistics.mean(g[0] for g in gpu),
                          peak_encoder_percent=max(g[1] for g in gpu))), flush=True)


def run():
    if not os.environ.get("KANSO_ISOLATED_SESSION"):
        raise SystemExit("Run with scripts/run-isolated-session.py")
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/media.json"
    config.parent.mkdir(exist_ok=True)
    output = "\n[output:HEADLESS-1]\nmode = 1920x1080@120000\n"
    with wayfire_session(extra_plugins="ext-toplevel", extra_config=output) as session:
        runtime, display, _, socket = session
        os.environ.update(WAYLAND_DISPLAY=display, WAYFIRE_SOCKET=str(socket),
                          SDL_VIDEODRIVER="wayland", GDK_BACKEND="wayland")
        workload = runtime / "render-load"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl2"], text=True)
        subprocess.run(["cc", "-O2", APP / "tests/render-load.c", "-o", workload,
                        *flags.split(), "-lGL"], check=True)
        for cap, modes in [(0, [0, 1, 3, 1, 3, 0, 3, 0, 1]), (90, [0, 1, 3, 3, 1, 0])]:
            with (runtime / "frames").open("w") as frames:
                load = subprocess.Popen([workload, str(cap)], stdout=frames)
            try:
                time.sleep(2)
                for mode in modes:
                    daemon = None
                    if mode:
                        config.write_text(json.dumps(dict(quality=mode - 1)))
                        daemon = subprocess.Popen(["kanso-media-daemon"])
                    try:
                        sample(runtime, cap, ("off", "720p30", "", "1080p60")[mode], daemon)
                    finally:
                        if daemon:
                            subprocess.run(["kanso-media", "lock"], timeout=5, check=True)
                            daemon.terminate()
                            daemon.wait(timeout=5)
            finally:
                load.kill()
                load.wait()


if __name__ == "__main__":
    run()
