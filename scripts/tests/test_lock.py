#!/usr/bin/env python3
"""Unit tests for Kanso OS safe screen-lock wrapper (kanso-lock) and hyprlock config."""

from __future__ import annotations

import os
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
KANSO_LOCK = REPO_ROOT / "configs" / "bin" / "kanso-lock"
HYPRLOCK_CONF = REPO_ROOT / "configs" / "skel" / ".config" / "hypr" / "hyprlock.conf"


class TestKansoLock(unittest.TestCase):
    def _run(self, *args: str, blank_password: str | None = None) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        if blank_password is None:
            env.pop("KANSO_LOCK_TEST_BLANK_PASSWORD", None)
        else:
            env["KANSO_LOCK_TEST_BLANK_PASSWORD"] = blank_password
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

    def test_password_account_execs_hyprlock_with_grace_on_idle(self) -> None:
        proc = self._run("--idle", "--dry-run", blank_password="0")
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertIn("exec hyprlock --grace 2", proc.stdout)

    def test_password_account_execs_hyprlock_without_grace_on_manual_and_sleep(self) -> None:
        for mode in ("--manual", "--sleep"):
            proc = self._run(mode, "--dry-run", blank_password="0")
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            self.assertIn("exec hyprlock (", proc.stdout)
            self.assertNotIn("--grace", proc.stdout)

    def test_unknown_option_fails_with_usage_error(self) -> None:
        proc = self._run("--nonexistent", blank_password="1")
        self.assertEqual(proc.returncode, 2)
        self.assertIn("unknown option", proc.stderr)

    def test_hyprlock_conf_avoids_removed_v09_keys(self) -> None:
        text = HYPRLOCK_CONF.read_text(encoding="utf-8")
        self.assertNotIn("disable_loading_bar", text)
        self.assertNotIn("grace =", text)
        self.assertIn("ignore_empty_input = true", text)


if __name__ == "__main__":
    unittest.main()
