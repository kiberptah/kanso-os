"""Compare replay settings on a synthetic 1080p OpenGL load. Requires SDL2 and nvidia-smi."""

import argparse
import itertools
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


def amd_encoder_ns(pid, pci):
    # A VA display can duplicate the same DRM client fd. Count it once.
    clients = {}
    for fd in Path(f"/proc/{pid}/fdinfo").glob("*"):
        try:
            fields = dict(line.split(":", 1) for line in fd.read_text().splitlines() if ":" in line)
        except OSError:
            continue
        if fields.get("drm-pdev", "").strip() == pci and "drm-engine-enc" in fields:
            clients[fields["drm-client-id"]] = int(fields["drm-engine-enc"].split()[0])
    return sum(clients.values())


def packets(directory):
    # Probe closed segments after sampling so ffprobe cannot affect frame times.
    rows = (directory / "segments.csv").read_text().splitlines()[-3:]
    assert len(rows) == 3, "Missing completed replay segments"
    counts = []
    for row in rows:
        name, start, end = row.split(",")
        assert abs(float(end) - float(start) - 1) < 0.01, row
        counts.append(int(subprocess.check_output([
            "ffprobe", "-v", "error", "-count_packets", "-select_streams", "v:0",
            "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0", directory / name
        ], timeout=5)))
    return round(statistics.mean(counts), 2)


def unique_frames(directory):
    # Unpaced decoding distinguishes actual changes from repeated images
    # and avoids synthesizing missing frames to satisfy the nominal FPS.
    name = (directory / "segments.csv").read_text().splitlines()[-1].split(",")[0]
    hashes = subprocess.check_output([
        "ffmpeg", "-v", "error", "-xerror", "-i", directory / name,
        "-fps_mode", "passthrough", "-f", "framemd5", "-"
    ], text=True, timeout=10)
    return len({line.split(",")[-1] for line in hashes.splitlines() if not line.startswith("#")})


def sample(runtime, capped, mode, daemon, pci, expected=None):
    time.sleep(2)
    # Include both encoders. Short-lived discovery probes may exit between samples.
    initial = {}
    if daemon:
        for pid in descendants(daemon.pid):
            try:
                initial[pid] = cpu_seconds(pid)
            except OSError:
                pass
    counters = {pid: amd_encoder_ns(pid, pci) for pid in initial} if pci else {}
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
    details = {}
    if pci:
        deltas = [amd_encoder_ns(pid, pci) - value for pid, value in counters.items()]
        assert sum(d > 0 for d in deltas) == 2, f"Both streams must encode on {pci}: {deltas}"
        details["amd_encode_percent"] = round(sum(deltas) / (elapsed * 1e7), 2)
    if daemon:
        paths = {p.parent for p in (runtime / "kanso-media").rglob("*.mkv") if p.stat().st_size}
        assert daemon.poll() is None and len(paths) == 2, "Expected both replay streams"
        details["packets_per_second"] = sorted(packets(p) for p in paths)
        if expected:
            log = (runtime / "encoder.log").read_text()
            assert log.count(expected) == 2, log
            details["unique_frames"] = sorted(unique_frames(p) for p in paths)
            assert min(details["unique_frames"]) > 1, "Static capture of animated workload"
    print(json.dumps(dict(**details, cap=capped, mode=mode, fps=round(1000 / statistics.mean(times), 2),
                          p99_ms=round(times[int(.99 * len(times))], 2),
                          media_cpu_cores=round(cpu / elapsed, 3),
                          gpu_percent=statistics.mean(g[0] for g in gpu),
                          peak_encoder_percent=max(g[1] for g in gpu))), flush=True)


def run():
    if not os.environ.get("KANSO_ISOLATED_SESSION"):
        raise SystemExit("Run with scripts/run-isolated-session.py")
    parser = argparse.ArgumentParser()
    parser.add_argument("--compare-amd", type=Path, help="AMD render node to compare with NVENC")
    parser.add_argument("--compare-transfer", action="store_true",
                        help="compare NVENC and both AMD paths in balanced order")
    args = parser.parse_args()
    if args.compare_transfer and not args.compare_amd:
        parser.error("--compare-transfer requires --compare-amd NODE")
    passes = [(0, [0, 1, 3, 1, 3, 0, 3, 0, 1]), (90, [0, 1, 3, 3, 1, 0])]
    pci = None
    if args.compare_amd:
        if "KANSO_MEDIA_SOFTWARE" in os.environ:
            parser.error("Remove KANSO_MEDIA_SOFTWARE for hardware comparisons")
        device = Path("/sys/class/drm") / args.compare_amd.resolve(strict=True).name / "device"
        assert (device / "vendor").read_text().strip() == "0x1002", "Expected an AMD render node"
        pci = device.resolve().name
        # Negative modes use the same quality on the alternate device.
        passes = [(0, [0, 1, -1, -3, 3, -1, 1, 3, -3, 0, -3, 3, 0, -1, 1]),
                  (90, [0, 1, -1, -3, 3, 3, -3, -1, 1, 0])]
    passes = [(cap, [(abs(m), "amd" if m < 0 else "auto") for m in modes])
              for cap, modes in passes]
    if args.compare_transfer:
        # Six uncapped blocks rotate every order. Reverse the two capped
        # blocks. Keep the three encoders adjacent at a given quality.
        passes = []
        for cap, orders in [(0, itertools.permutations(("auto", "amd", "gpu"))),
                            (90, [("auto", "amd", "gpu"), ("gpu", "amd", "auto")])]:
            modes = []
            for i, order in enumerate(orders):
                modes.append((0, "auto"))
                for quality in ((1, 3) if i % 2 == 0 else (3, 1)):
                    modes.extend((quality, backend) for backend in order)
            passes.append((cap, modes))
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
        for cap, modes in passes:
            with (runtime / "frames").open("w") as frames:
                load = subprocess.Popen([workload, str(cap)], stdout=frames)
            try:
                time.sleep(2)
                for mode, backend in modes:
                    daemon = expected = None
                    label = ("off", "720p30", "", "1080p60")[mode]
                    if mode:
                        config.write_text(json.dumps(dict(quality=mode - 1, replay_enabled=True)))
                        env = os.environ.copy()
                        if args.compare_amd:
                            env.pop("KANSO_MEDIA_VAAPI_DEVICE", None)
                            if backend != "auto":
                                env["KANSO_MEDIA_VAAPI_DEVICE"] = str(args.compare_amd)
                                label = backend + "-" + label
                        if args.compare_transfer:
                            env["KANSO_MEDIA_GPU_TRANSFER"] = "1" if backend == "gpu" else "0"
                            expected = {"auto": "DMA-BUF / OpenGL NVENC",
                                        "amd": "shared memory / h264_vaapi",
                                        "gpu": "triple-buffered OpenGL NV12"}[backend]
                            with (runtime / "encoder.log").open("w") as log:
                                daemon = subprocess.Popen(["kanso-media-daemon"], env=env, stderr=log)
                        else:
                            daemon = subprocess.Popen(["kanso-media-daemon"], env=env)
                    try:
                        sample(runtime, cap, label, daemon, pci if backend != "auto" else None, expected)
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
