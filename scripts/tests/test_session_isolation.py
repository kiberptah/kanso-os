#!/usr/bin/env python3
"""Verify session isolation on Linux, using only disposable parent sessions."""

import ast
import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / "run-isolated-session.py"
TEST = Path(__file__).resolve()


def portal_probe(nested: bool) -> None:
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise RuntimeError("portal probe requires a private test session")
    reply = subprocess.check_output([
        "gdbus", "call", "--session", "--timeout", "4",
        "--dest", "org.freedesktop.portal.Documents",
        "--object-path", "/org/freedesktop/portal/documents",
        "--method", "org.freedesktop.portal.Documents.GetMountPoint",
    ], text=True, timeout=6)
    mount = runtime / "doc"
    if ast.literal_eval(reply) != (os.fsencode(mount),):
        raise RuntimeError(f"portal on wrong runtime directory: {reply}")
    path = mount / "by-app"
    dev = path.stat().st_dev
    if dev == runtime.stat().st_dev:
        raise RuntimeError("portal is not mounted")
    print(runtime, dev, flush=True)
    if nested:
        # Model a running Flatpak holding the old mount open. Even a portal
        # answering GetMountPoint can lose its by-app tree on the host.
        fd = os.open(path, os.O_PATH | os.O_DIRECTORY)
        try:
            subprocess.run([RUNNER, "--", sys.executable, TEST, "--child"], check=True, timeout=12)
            if path.stat().st_dev != dev:
                raise RuntimeError("outer portal mount replaced during nested test")
        finally:
            os.close(fd)


@unittest.skipUnless(sys.platform.startswith("linux"), "uses Linux procfs and D-Bus")
class TestSessionIsolation(unittest.TestCase):
    def setUp(self) -> None:
        # Even a regression in the runner must never give these tests a real
        # session bus, user config, or live runtime directory.
        temp = tempfile.TemporaryDirectory(prefix="kanso-parent-", dir="/tmp")
        self.addCleanup(temp.cleanup)
        self.parent = Path(temp.name)
        self.env = {
            "PATH": os.environ["PATH"], "HOME": temp.name, "XDG_RUNTIME_DIR": temp.name,
            "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/missing/system",
            "DBUS_SESSION_BUS_ADDRESS": "unix:path=/missing/session",
        }

    def test_isolate_session_before_bus_activation_and_clean_up(self) -> None:
        cleared = ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "WAYFIRE_SOCKET",
                   "XAUTHORITY", "XDG_SESSION_ID", "PULSE_SERVER", "BROADWAY_DISPLAY"]
        private = ["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
                   "XDG_DATA_HOME", "XDG_STATE_HOME", "TMPDIR"]
        self.env.update({key: "inherited" for key in cleared})
        self.env.update({key: str(self.parent) for key in private})
        probe = """
import json, os, stat, sys
print(json.dumps([dict(os.environ), [stat.S_IMODE(os.stat(os.environ[k]).st_mode) for k in sys.argv[1:]]]))
sys.exit(23)
"""
        result = subprocess.run([RUNNER, "--", sys.executable, "-c", probe, *private],
                                env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 23, result.stderr)
        env, permissions = json.loads(result.stdout)
        self.assertEqual(permissions, [0o700] * len(private))
        self.assertTrue(set(cleared).isdisjoint(env))
        root = Path(env["XDG_RUNTIME_DIR"]).parent
        self.assertTrue(all(Path(env[k]).parent == root for k in private))
        self.assertEqual(env["KANSO_ISOLATED_SESSION"], env["XDG_RUNTIME_DIR"])
        self.assertNotEqual(env["DBUS_SESSION_BUS_ADDRESS"], self.env["DBUS_SESSION_BUS_ADDRESS"])
        self.assertEqual(env["DBUS_SYSTEM_BUS_ADDRESS"], f"unix:path={root}/no-system-bus")
        self.assertFalse(root.exists())

    def test_exited_orphans_are_reaped_while_the_session_runs(self) -> None:
        probe = """
import os, subprocess, sys, time
script = "import subprocess; print(subprocess.Popen(['sleep', '0.1']).pid)"
pid = int(subprocess.check_output([sys.executable, "-c", script]))
for i in range(100):
    if not os.path.exists(f"/proc/{pid}"):
        sys.exit(0)
    time.sleep(0.01)
sys.exit("orphaned helper still visible to process discovery")
"""
        subprocess.run([RUNNER, "--", sys.executable, "-c", probe],
                       env=self.env, check=True, timeout=10)

    def test_interrupt_reaps_detached_helpers(self) -> None:
        probe = """
import os, subprocess, time
helper = subprocess.Popen(["sleep", "10"], start_new_session=True)
print(os.environ["XDG_RUNTIME_DIR"], helper.pid, flush=True)
time.sleep(10)
"""
        with subprocess.Popen([RUNNER, "--", sys.executable, "-c", probe], env=self.env,
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as runner:
            self.assertTrue(select.select([runner.stdout], [], [], 5)[0])
            runtime, pid = runner.stdout.readline().split()
            runner.terminate()
            _, err = runner.communicate(timeout=6)
            self.assertEqual(runner.returncode, 128 + signal.SIGTERM, err)
        self.assertFalse(Path(f"/proc/{pid}").exists())
        self.assertFalse(Path(runtime).parent.exists())

    def test_timeout_reaps_detached_helpers_and_returns_124(self) -> None:
        probe = """
import os, subprocess, time
helper = subprocess.Popen(["sleep", "30"], start_new_session=True)
print(os.environ["XDG_RUNTIME_DIR"], helper.pid, flush=True)
time.sleep(30)
"""
        result = subprocess.run([RUNNER, "--timeout", "0.5", "--", sys.executable, "-c", probe],
                                env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 124, result.stderr)
        self.assertIn("timed out", result.stderr)
        runtime, pid = result.stdout.strip().split()
        self.assertFalse(Path(f"/proc/{pid}").exists())
        self.assertFalse(Path(runtime).parent.exists())

    def test_sigkill_runner_signals_child_session(self) -> None:
        probe = """
import os, time
print(os.getpid(), os.getppid(), flush=True)
time.sleep(30)
"""
        with subprocess.Popen([RUNNER, "--", sys.executable, "-c", probe], env=self.env,
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as runner:
            self.assertTrue(select.select([runner.stdout], [], [], 5)[0])
            child_pid, dbus_pid = runner.stdout.readline().split()
            runner.kill()
            runner.wait(timeout=5)
        # PR_SET_PDEATHSIG delivers SIGTERM to dbus-run-session, which terminates the child.
        import time
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and (Path(f"/proc/{dbus_pid}").exists() or Path(f"/proc/{child_pid}").exists()):
            time.sleep(0.05)
        self.assertFalse(Path(f"/proc/{dbus_pid}").exists())
        self.assertFalse(Path(f"/proc/{child_pid}").exists())

    def test_reports_lost_caller_socket(self) -> None:
        path = self.parent / "kanso-fixture.sock"
        with socket.socket(socket.AF_UNIX) as sock:
            sock.bind(str(path))
            result = subprocess.run([RUNNER, "--", "unlink", path], env=self.env,
                                    capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 125)
        self.assertIn(str(path), result.stderr)

    @unittest.skipUnless(
        shutil.which("gdbus") and os.access("/dev/fuse", os.R_OK | os.W_OK)
        and Path("/usr/share/dbus-1/services/org.freedesktop.portal.Documents.service").is_file(),
        "requires an installed document portal and usable /dev/fuse",
    )
    def test_nested_real_document_portal_preserves_parent(self) -> None:
        result = subprocess.run([RUNNER, "--", sys.executable, TEST, "--parent"],
                                env=self.env, capture_output=True, text=True, timeout=25)
        self.assertEqual(result.returncode, 0, result.stderr)
        outer, inner = (line.split() for line in result.stdout.splitlines())
        self.assertNotEqual(outer[0], inner[0])
        self.assertNotEqual(outer[1], inner[1])
        for path, _ in (outer, inner):
            self.assertFalse(Path(path).parent.exists())


if __name__ == "__main__":
    if sys.argv[1:] in (["--parent"], ["--child"]):
        portal_probe(sys.argv[1] == "--parent")
    else:
        unittest.main()
