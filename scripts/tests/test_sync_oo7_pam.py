#!/usr/bin/env python3
"""Unit tests for configs/lib/sync-oo7-pam.py (runs headless with stdlib unittest)."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent


def _load_sync_oo7_pam():
    mod_path = REPO_ROOT / "configs" / "lib" / "sync-oo7-pam.py"
    spec = importlib.util.spec_from_file_location("sync_oo7_pam", mod_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class TestSyncOo7Pam(unittest.TestCase):
    def test_wires_greetd_and_passwd_idempotently(self) -> None:
        mod = _load_sync_oo7_pam()
        greetd_sample = (
            "#%PAM-1.0\n\n"
            "auth       required     pam_securetty.so\n"
            "auth       requisite    pam_nologin.so\n"
            "auth       include      system-local-login\n"
            "account    include      system-local-login\n"
            "session    include      system-local-login\n"
        )
        passwd_sample = (
            "#%PAM-1.0\n"
            "auth\t\tinclude\t\tsystem-auth\n"
            "account\t\tinclude\t\tsystem-auth\n"
            "password\tinclude\t\tsystem-auth\n"
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pam_dir = root / "etc" / "pam.d"
            pam_dir.mkdir(parents=True)
            greetd = pam_dir / "greetd"
            passwd = pam_dir / "passwd"
            greetd.write_text(greetd_sample, encoding="utf-8")
            passwd.write_text(passwd_sample, encoding="utf-8")

            self.assertTrue(mod.sync_oo7_pam(root))

            greetd_lines = greetd.read_text(encoding="utf-8").splitlines()
            self.assertIn(mod.GREETD_AUTH_LINE, greetd_lines)
            self.assertIn(mod.GREETD_SESSION_LINE, greetd_lines)
            self.assertGreater(
                greetd_lines.index(mod.GREETD_AUTH_LINE),
                greetd_lines.index("auth       include      system-local-login"),
            )
            self.assertLess(
                greetd_lines.index(mod.GREETD_AUTH_LINE),
                greetd_lines.index("account    include      system-local-login"),
            )
            self.assertGreater(
                greetd_lines.index(mod.GREETD_SESSION_LINE),
                greetd_lines.index("session    include      system-local-login"),
            )

            passwd_lines = passwd.read_text(encoding="utf-8").splitlines()
            self.assertIn(mod.PASSWD_PASSWORD_LINE, passwd_lines)
            self.assertGreater(
                passwd_lines.index(mod.PASSWD_PASSWORD_LINE),
                passwd_lines.index("password\tinclude\t\tsystem-auth"),
            )

            # Second run must be a strict no-op
            self.assertFalse(mod.sync_oo7_pam(root))

    def test_missing_pam_files_do_not_fail(self) -> None:
        mod = _load_sync_oo7_pam()
        with tempfile.TemporaryDirectory() as tmp:
            self.assertFalse(mod.sync_oo7_pam(Path(tmp)))

    def test_preserves_existing_custom_pam_oo7_entry(self) -> None:
        mod = _load_sync_oo7_pam()
        custom_greetd = (
            "#%PAM-1.0\n"
            "auth       include      system-local-login\n"
            "auth       optional     pam_oo7.so\n"
            "account    include      system-local-login\n"
            "session    include      system-local-login\n"
            "session    optional     pam_oo7.so auto_start\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pam_dir = root / "etc" / "pam.d"
            pam_dir.mkdir(parents=True)
            greetd = pam_dir / "greetd"
            greetd.write_text(custom_greetd, encoding="utf-8")

            self.assertFalse(mod.sync_oo7_pam(root))
            self.assertEqual(greetd.read_text(encoding="utf-8"), custom_greetd)

    def test_oo7_systemd_overrides_and_wayfire_blank_unlock(self) -> None:
        portal_unit = REPO_ROOT / "configs" / "etc" / "systemd" / "user" / "oo7-portal.service"
        self.assertTrue(portal_unit.is_file())
        portal_text = portal_unit.read_text(encoding="utf-8")
        portal_active_lines = [
            ln.strip() for ln in portal_text.splitlines() if ln.strip() and not ln.strip().startswith("#")
        ]
        self.assertIn("BusName=org.freedesktop.impl.portal.desktop.oo7", portal_active_lines)
        self.assertIn("ConditionUser=!@system", portal_active_lines)
        self.assertFalse(any(ln.startswith("Requisite=") for ln in portal_active_lines))

        old_dropin = REPO_ROOT / "configs" / "etc" / "systemd" / "user" / "oo7-portal.service.d" / "kanso.conf"
        self.assertFalse(old_dropin.exists())

        daemon_dropin = REPO_ROOT / "configs" / "etc" / "systemd" / "user" / "oo7-daemon.service.d" / "kanso.conf"
        self.assertTrue(daemon_dropin.is_file())
        self.assertIn("ConditionUser=!@system", daemon_dropin.read_text(encoding="utf-8"))

        wayfire_ini = (REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini").read_text(encoding="utf-8")
        self.assertIn("dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP=wayfire", wayfire_ini)
        self.assertIn("kanso-prompter unlock-blank", wayfire_ini)


if __name__ == "__main__":
    unittest.main()
