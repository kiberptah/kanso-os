#!/usr/bin/env python3
"""Unit tests for Kanso OS safe screen-lock wrapper (kanso-lock) and hyprlock config."""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
KANSO_LOCK = REPO_ROOT / "configs" / "bin" / "kanso-lock"
HYPRLOCK_CONF = REPO_ROOT / "configs" / "skel" / ".config" / "hypr" / "hyprlock.conf"


class TestKansoLock(unittest.TestCase):
    def _run(
        self,
        *args: str,
        blank_password: str | None = None,
        extra_env: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        if blank_password is None:
            env.pop("KANSO_LOCK_TEST_BLANK_PASSWORD", None)
        else:
            env["KANSO_LOCK_TEST_BLANK_PASSWORD"] = blank_password
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            ["bash", str(KANSO_LOCK), *args],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )

    def test_blank_password_skips_hyprlock_in_all_modes(self) -> None:
        for mode in ("--idle", "--sleep", "--manual"):
            proc = self._run(mode, "--dry-run", blank_password="1")
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            self.assertIn("skip hyprlock", proc.stdout)
            self.assertIn("blank password", proc.stdout)

    def test_password_account_launches_detached_hyprlock_with_grace_on_idle(self) -> None:
        proc = self._run("--idle", "--dry-run", blank_password="0")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertIn("launch detached hyprlock --grace 2", proc.stdout)

    def test_password_account_sleep_is_detached_and_manual_execs_without_grace(self) -> None:
        proc_sleep = self._run("--sleep", "--dry-run", blank_password="0")
        self.assertEqual(proc_sleep.returncode, 0, msg=proc_sleep.stderr)
        self.assertIn("launch detached hyprlock and wait up to 3000ms for lock confirmation (", proc_sleep.stdout)
        self.assertNotIn("--grace", proc_sleep.stdout)

        proc_manual = self._run("--manual", "--dry-run", blank_password="0")
        self.assertEqual(proc_manual.returncode, 0, msg=proc_manual.stderr)
        self.assertIn("exec hyprlock (", proc_manual.stdout)
        self.assertNotIn("--grace", proc_manual.stdout)

    def test_ignores_spoofed_user_env_var(self) -> None:
        import pwd

        real_user = pwd.getpwuid(os.getuid()).pw_name
        proc = self._run("--manual", "--dry-run", blank_password="0", extra_env={"USER": "spoofed_root"})
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertIn(f"user={real_user})", proc.stdout)
        self.assertNotIn("spoofed_root", proc.stdout)

    def test_unknown_option_fails_with_usage_error(self) -> None:
        proc = self._run("--nonexistent", blank_password="1")
        self.assertEqual(proc.returncode, 2)
        self.assertIn("unknown option", proc.stderr)

    def test_hyprlock_conf_avoids_removed_v09_keys(self) -> None:
        text = HYPRLOCK_CONF.read_text(encoding="utf-8")
        self.assertNotIn("disable_loading_bar", text)
        self.assertNotIn("grace =", text)
        self.assertIn("ignore_empty_input = true", text)


_STUB_HYPRLOCK = textwrap.dedent(
    """\
    #!/bin/bash
    # Stub hyprlock: plain bash shebang (no env) keeps the process comm "hyprlock" for pgrep.
    echo "$$" > "${STUB_PIDFILE}"
    printf '%s\\n' "$*" > "${STUB_ARGS_FILE}"
    echo "Hyprlock version stub"
    if [[ -n "${STUB_LOCK_DELAY:-}" ]]; then
        sleep "${STUB_LOCK_DELAY}"
        date +%s.%N > "${STUB_LOCKED_AT}"
        echo "DEBUG ]: onLockLocked called"
    fi
    sleep "${STUB_LINGER:-6}"
    """
)


@unittest.skipUnless(shutil.which("pgrep") and shutil.which("setsid"), "pgrep/setsid required")
class TestKansoLockSleepTiming(unittest.TestCase):
    """Behavioral: --sleep must hold swayidle's sleep delay until hyprlock reports locked."""

    def setUp(self) -> None:
        if subprocess.run(["pgrep", "-u", str(os.getuid()), "-x", "hyprlock"], capture_output=True).returncode == 0:
            self.skipTest("a hyprlock process is already running for this user")
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.runtime_dir = self.tmp / "run"
        self.runtime_dir.mkdir(mode=0o700)
        self.stub = self.tmp / "stubbin" / "hyprlock"
        self.stub.parent.mkdir()
        self.stub.write_text(_STUB_HYPRLOCK, encoding="utf-8")
        self.stub.chmod(0o755)
        self.script = self.tmp / "kanso-lock"
        text = KANSO_LOCK.read_text(encoding="utf-8")
        self.assertIn("/usr/bin/hyprlock", text)
        self.script.write_text(text.replace("/usr/bin/hyprlock", str(self.stub)), encoding="utf-8")
        self.pidfile = self.tmp / "stub.pid"
        self.args_file = self.tmp / "stub.args"
        self.locked_at = self.tmp / "stub.locked_at"
        # Cleanups run LIFO: kill the stub (reads the pidfile) before removing the temp dir.
        self.addCleanup(self._tmp.cleanup)
        self.addCleanup(self._kill_stub)

    def _kill_stub(self) -> None:
        deadline = time.monotonic() + 2.0
        while not self.pidfile.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        if not self.pidfile.exists():
            return
        try:
            pid = int(self.pidfile.read_text(encoding="utf-8").strip())
        except ValueError:
            return
        for kill in (lambda: os.killpg(pid, signal.SIGKILL), lambda: os.kill(pid, signal.SIGKILL)):
            try:
                kill()
            except (ProcessLookupError, PermissionError):
                pass

    def _run(self, mode: str, **stub_env: str) -> tuple[subprocess.CompletedProcess[str], float, float]:
        env = dict(os.environ)
        env.update(
            {
                "KANSO_LOCK_TEST_BLANK_PASSWORD": "0",
                "XDG_RUNTIME_DIR": str(self.runtime_dir),
                "STUB_PIDFILE": str(self.pidfile),
                "STUB_ARGS_FILE": str(self.args_file),
                "STUB_LOCKED_AT": str(self.locked_at),
            }
        )
        env.pop("STUB_LOCK_DELAY", None)
        env.update(stub_env)
        start = time.time()
        proc = subprocess.run(
            ["bash", str(self.script), mode],
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=15,
        )
        end = time.time()
        return proc, start, end

    def test_sleep_waits_for_hyprlock_lock_confirmation(self) -> None:
        # A stale marker from a previous run must not satisfy the wait (log is truncated per run).
        log_dir = self.runtime_dir / "kanso-lock"
        log_dir.mkdir(mode=0o700)
        (log_dir / "hyprlock-sleep.log").write_text("DEBUG ]: onLockLocked called\n", encoding="utf-8")

        proc, start, end = self._run("--sleep", STUB_LOCK_DELAY="1.0")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertTrue(self.locked_at.exists(), msg="kanso-lock --sleep returned before hyprlock reported locked")
        locked_at = float(self.locked_at.read_text(encoding="utf-8").strip())
        self.assertGreaterEqual(end, locked_at, msg="returned before the stub reported locked")
        self.assertGreaterEqual(end - start, 1.0)
        self.assertLess(end - start, 2.8, msg="waited for the timeout although the lock was confirmed")
        self.assertEqual(proc.stderr, "")
        # hyprlock keeps running detached after kanso-lock exits.
        pid = int(self.pidfile.read_text(encoding="utf-8").strip())
        os.kill(pid, 0)
        self.assertNotIn("--grace", self.args_file.read_text(encoding="utf-8"))

    def test_sleep_returns_within_bound_when_lock_never_confirmed(self) -> None:
        proc, start, end = self._run("--sleep", STUB_LINGER="8")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        elapsed = end - start
        self.assertGreaterEqual(elapsed, 2.9)
        self.assertLess(elapsed, 4.5, msg="must stay below logind's default 5s InhibitDelayMaxSec")
        self.assertIn("did not confirm the session lock within 3000ms", proc.stderr)
        self.assertFalse(self.locked_at.exists())

    def test_sleep_returns_early_when_hyprlock_exits_without_locking(self) -> None:
        proc, start, end = self._run("--sleep", STUB_LINGER="0.3")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertLess(end - start, 2.5)
        self.assertIn("exited before confirming", proc.stderr)

    def test_sleep_returns_fast_when_hyprlock_crashes_immediately(self) -> None:
        # Immediate crash (<50ms, before pgrep could observe it) must not burn the 3s timeout.
        self.stub.write_text("#!/bin/bash\nexit 1\n", encoding="utf-8")
        self.stub.chmod(0o755)
        proc, start, end = self._run("--sleep")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertLess(end - start, 1.0, msg="immediate hyprlock crash should fail open without burning 3s timeout")
        self.assertIn("exited before confirming", proc.stderr)

    def test_idle_detaches_without_waiting_for_lock(self) -> None:
        proc, start, end = self._run("--idle", STUB_LOCK_DELAY="2.0")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertLess(end - start, 1.5)
        self.assertFalse(self.locked_at.exists())
        deadline = time.monotonic() + 2.0
        while not self.args_file.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertIn("--grace 2", self.args_file.read_text(encoding="utf-8"))

    def test_existing_hyprlock_short_circuits_sleep(self) -> None:
        first, _, _ = self._run("--sleep", STUB_LOCK_DELAY="0.2")
        self.assertEqual(first.returncode, 0, msg=first.stderr)
        self.locked_at.unlink()
        proc, start, end = self._run("--sleep", STUB_LOCK_DELAY="1.5")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertLess(end - start, 1.0)
        self.assertFalse(self.locked_at.exists())


if __name__ == "__main__":
    unittest.main()
