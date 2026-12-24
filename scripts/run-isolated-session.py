#!/usr/bin/env python3
"""Run a Linux desktop test in a disposable home and private D-Bus session.

Usage: scripts/run-isolated-session.py [--timeout SECONDS] -- COMMAND [ARG ...]
Extra environment settings belong after --, e.g. -- env GDK_BACKEND=x11 ...
A default timeout may also be set via KANSO_ISOLATED_SESSION_TIMEOUT (seconds).
This isolates normal desktop clients. It is not a sandbox for untrusted code.
"""

from __future__ import annotations

import ctypes
import math
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time


def private_environment(root: Path) -> dict[str, str]:
    # The bus must see these paths *before* it activates any services. Changing
    # them in the client alone leaves the portal using the caller's mount.
    keep = ("PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "TERM", "WLR_RENDER_DRM_DEVICE")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    for key, name in {
        "HOME": "home",
        "XDG_RUNTIME_DIR": "run",
        "XDG_CONFIG_HOME": "config",
        "XDG_CACHE_HOME": "cache",
        "XDG_DATA_HOME": "data",
        "XDG_STATE_HOME": "state",
        "TMPDIR": "tmp",
    }.items():
        path = root / name
        path.mkdir(mode=0o700)
        env[key] = str(path)
    env.update(
        KANSO_ISOLATED_SESSION=env["XDG_RUNTIME_DIR"],
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={root}/no-system-bus",
        GSETTINGS_BACKEND="memory",
        NO_AT_BRIDGE="1",
        PYTHONDONTWRITEBYTECODE="1",
    )
    return env


def mounts() -> dict[Path, tuple[str, str, str]]:
    result = {}
    for line in Path("/proc/self/mountinfo").read_text(errors="surrogateescape").splitlines():
        fields, fs = line.split(" - ", 1)
        parts = fields.split()
        path = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), parts[4])
        result[Path(path)] = (parts[0], parts[2], fs.split()[0])
    return result


def session_state(runtime: Path) -> dict[Path, tuple]:
    """Inspect existing endpoints only. Never activate or restart user services."""
    state = {}
    table = mounts()
    for path in (runtime / "doc", runtime / "gvfs"):
        if path in table:
            target = path / "by-app" if path.name == "doc" else path
            # A disconnected FUSE filesystem can still appear in mountinfo.
            subprocess.run(["/usr/bin/stat", "--", target], timeout=2, check=True,
                           stdout=subprocess.DEVNULL)
            state[path] = table[path]
    for pattern in ("bus", "kanso-*.sock", "wayfire-*.socket", "wayland-*"):
        for path in runtime.glob(pattern):
            st = path.lstat()
            if stat.S_ISSOCK(st.st_mode):
                state[path] = (st.st_dev, st.st_ino)
    return state


def reap_descendants() -> None:
    # A subreaper adopts even double-forked and setsid() helpers. Only signal
    # our direct children. Their PIDs cannot be reused until we reap them.
    start = time.monotonic()
    signalled = set()
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        elapsed = time.monotonic() - start
        if elapsed > 3:
            raise RuntimeError("test descendants still running after cleanup")
        if elapsed > 0.1:  # Give normally exiting D-Bus services time to finish.
            sig = signal.SIGTERM if elapsed < 1 else signal.SIGKILL
            for pid in Path("/proc/thread-self/children").read_text().split():
                if (pid, sig) not in signalled:
                    try:
                        os.kill(int(pid), sig)
                    except ProcessLookupError:
                        pass
                    signalled.add((pid, sig))
        time.sleep(0.02)


def cleanup(root: Path) -> None:
    reap_descendants()
    # Never walk into a remaining mount with rmtree. Limit any explicit
    # unmount to a FUSE mount created inside this invocation's private tree.
    for path, (_, _, fs) in sorted(mounts().items(), reverse=True):
        if root in path.parents and (fs == "fuse" or fs.startswith("fuse.")):
            subprocess.run(["fusermount3", "-u", "--", path], timeout=2, check=True)
    if any(path.is_relative_to(root) for path in mounts()):
        raise RuntimeError(f"mount still present under {root}, leaving directory intact")
    shutil.rmtree(root)


class _SessionTimeout(BaseException):
    pass


def interrupted(signum: int, _frame: object) -> None:
    raise SystemExit(128 + signum)


def timed_out_handler(_signum: int, _frame: object) -> None:
    raise _SessionTimeout()


def parse_timeout(raw: str) -> float:
    try:
        value = float(raw)
    except ValueError as exc:
        raise ValueError(f"invalid timeout {raw!r}: expected positive seconds") from exc
    if not math.isfinite(value) or value <= 0:
        raise ValueError(f"invalid timeout {raw!r}: expected positive seconds")
    return value


def parse_args(argv: list[str]) -> tuple[float | None, list[str]]:
    timeout: float | None = None
    env_timeout = os.environ.get("KANSO_ISOLATED_SESSION_TIMEOUT", "").strip()
    if env_timeout:
        timeout = parse_timeout(env_timeout)

    idx = 0
    while idx < len(argv):
        arg = argv[idx]
        if arg == "--":
            cmd = argv[idx + 1:]
            if not cmd:
                raise ValueError("missing command after --")
            return timeout, cmd
        if arg == "--timeout":
            if idx + 1 >= len(argv):
                raise ValueError("--timeout requires a value in seconds")
            timeout = parse_timeout(argv[idx + 1])
            idx += 2
        elif arg.startswith("--timeout="):
            timeout = parse_timeout(arg.split("=", 1)[1])
            idx += 1
        else:
            raise ValueError(f"unexpected argument before --: {arg!r}")
    raise ValueError("missing -- separator")


def _child_preexec(parent_pid: int) -> None:
    # Start a fresh session and bind child lifetime to the supervisor so even
    # SIGKILL of run-isolated-session.py tears down dbus-run-session.
    os.setsid()
    libc = ctypes.CDLL(None, use_errno=True)
    # PR_SET_PDEATHSIG = 1
    libc.prctl(1, signal.SIGTERM, 0, 0, 0)
    if os.getppid() != parent_pid:
        os._exit(128 + signal.SIGTERM)


def _exec_with_pdeathsig(command: list[str]) -> None:
    # PR_SET_PDEATHSIG survives execvp() for non-setuid binaries, so if
    # dbus-run-session dies (e.g. after SIGKILL of run-isolated-session.py),
    # the test command receives SIGTERM instead of outliving its session.
    libc = ctypes.CDLL(None, use_errno=True)
    libc.prctl(1, signal.SIGTERM, 0, 0, 0)
    os.execvp(command[0], command)


def run(command: list[str], timeout: float | None = None) -> int:
    # PR_SET_CHILD_SUBREAPER is Linux-specific, like the mount checks below.
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "cannot supervise test descendants")
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    before = session_state(runtime)
    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    root = Path(tempfile.mkdtemp(prefix="kanso-test-", dir="/tmp"))
    parent_pid = os.getpid()
    timed_out = False
    try:
        for sig in signals:
            signal.signal(sig, interrupted)
        if timeout is not None:
            signal.signal(signal.SIGALRM, timed_out_handler)
            signal.setitimer(signal.ITIMER_REAL, timeout)
        with subprocess.Popen(
            ["dbus-run-session", "--", sys.executable, __file__, "--_exec", "--", *command],
            env=private_environment(root),
            preexec_fn=lambda: _child_preexec(parent_pid),
        ) as proc:
            try:
                # Reap adopted helpers throughout the test. Deferring this
                # until teardown leaves zombies visible to later pgrep calls.
                # Leave our command's exit status for Popen.__exit__.
                while True:
                    child = os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOWAIT)
                    if child.si_pid == proc.pid:
                        break
                    os.waitpid(child.si_pid, 0)
            except _SessionTimeout:
                timed_out = True
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                proc.kill()
            except BaseException:
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                proc.kill()
                raise
        if timed_out:
            print(f"run-isolated-session: timed out after {timeout:g}s", file=sys.stderr)
            return 124
        return proc.returncode if proc.returncode >= 0 else 128 - proc.returncode
    finally:
        if timeout is not None:
            signal.setitimer(signal.ITIMER_REAL, 0)
            signal.signal(signal.SIGALRM, signal.SIG_IGN)
        for sig in signals:
            signal.signal(sig, signal.SIG_IGN)
        try:
            cleanup(root)
        finally:
            after = session_state(runtime)
            changed = [str(p) for p in before if before[p] != after.get(p)]
            if changed:
                raise RuntimeError(f"caller session endpoints changed during test: {', '.join(changed)}")


if __name__ == "__main__":
    if sys.argv[1:3] == ["--_exec", "--"] and len(sys.argv) >= 4:
        try:
            _exec_with_pdeathsig(sys.argv[3:])
        except OSError as exc:
            print(f"run-isolated-session: {exc}", file=sys.stderr)
            raise SystemExit(127)
    if sys.argv[1:] == ["--help"]:
        print(__doc__, file=sys.stderr)
        raise SystemExit(0)
    try:
        timeout_sec, cmd = parse_args(sys.argv[1:])
    except ValueError as exc:
        print(f"run-isolated-session: {exc}\n\n{__doc__}", file=sys.stderr)
        raise SystemExit(2)
    try:
        raise SystemExit(run(cmd, timeout=timeout_sec))
    except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"run-isolated-session: {exc}", file=sys.stderr)
        raise SystemExit(125)
