#!/usr/bin/env python3
"""Exercise a candidate xdg-document-portal with real FUSE mounts.

scripts/run-isolated-session.py -- python3 scripts/tests/test_document_portal.py PATH_TO_BINARY
"""

from contextlib import contextmanager
import os
from pathlib import Path
import re
import subprocess
import sys
import time


@contextmanager
def portal(*command):
    child = subprocess.Popen(command)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def mounted(child, mount):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline and child.poll() is None:
        if (mount / "by-app").is_dir():
            return mount.stat().st_dev
        time.sleep(0.02)
    raise RuntimeError(f"portal pid {child.pid} did not mount {mount}, status {child.poll()}")


def exercise(binary):
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if (str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or
            not re.fullmatch(r"/tmp/kanso-test-[^/]+/run", str(runtime))):
        raise RuntimeError("run this test inside scripts/run-isolated-session.py")
    mount = runtime / "doc"
    if mount.exists() or mount.is_symlink():
        raise RuntimeError("expected an unused private runtime directory")

    with portal(binary) as original:
        device = mounted(original, mount)
        # A second bus with the *same disposable runtime directory* cannot
        # displace the first portal, even if it requests D-Bus replacement.
        for flags in ([], ["--replace"]):
            conflict = subprocess.run(["dbus-run-session", "--", binary, *flags], timeout=4)
            assert conflict.returncode == 6, conflict
            assert mounted(original, mount) == device

        # On the original bus, explicit D-Bus replacement is legitimate.
        with portal(binary, "--replace") as successor:
            assert original.wait(timeout=4) == 20
            mounted(successor, mount)

            # A pre-upgrade owner has no lock. Its responsive FUSE mount
            # must still prevent a new portal from taking over by pathname.
            (runtime / "xdg-document-portal.lock").unlink()
            conflict = subprocess.run(["dbus-run-session", "--", binary], timeout=4)
            assert conflict.returncode == 6, conflict
            device = mounted(successor, mount)

            # Hold a reference like a sandbox bind mount. The old FUSE
            # destroy callback cannot report this lazy unmount by itself.
            fd = os.open(mount / "by-app", os.O_PATH | os.O_DIRECTORY)
            try:
                subprocess.run(["fusermount3", "-u", "-z", "--", mount], check=True, timeout=3)
                assert successor.wait(timeout=4) == 21
                with portal(binary) as recovered:
                    assert mounted(recovered, mount) != device
                    recovered.terminate()
                    assert recovered.wait(timeout=4) == 0
            finally:
                os.close(fd)
    print("PASS document portal ownership, replacement, mount loss and recovery")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]).resolve(strict=True))
