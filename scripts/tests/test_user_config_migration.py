#!/usr/bin/env python3
"""Tests for configs/lib/kanso-migrate-user-config.py (Alt+F4 close / Super+Shift+Q kill migration)."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
MIGRATE = REPO_ROOT / "configs" / "lib" / "kanso-migrate-user-config.py"
SKEL_WAYFIRE = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
KANSO_SESSION = REPO_ROOT / "configs" / "bin" / "kanso-session"

NEW_CLOSE = b"close_top_view = <super> KEY_Q | <alt> KEY_F4\n"
OLD_CLOSE = b"close_top_view = <super> KEY_Q\n"
NEW_KILL = b"binding_kill_app = <super> <shift> KEY_Q\n"
OLD_KILL = b"binding_kill_app = <alt> KEY_F4\n"


def _old_default_config() -> bytes:
    """Current skel with only the two binding values reverted to the N-1 defaults."""
    data = SKEL_WAYFIRE.read_bytes()
    assert data.count(NEW_CLOSE) == 1 and data.count(NEW_KILL) == 1
    return data.replace(NEW_CLOSE, OLD_CLOSE).replace(NEW_KILL, OLD_KILL)


class TestUserConfigMigration(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.home = Path(self._tmp.name) / "home"
        self.config = self.home / ".config"
        self.state = self.home / ".local" / "state"
        self.config.mkdir(parents=True)
        self.ini = self.config / "wayfire.ini"
        self.marker = self.state / "kanso" / "migrations" / "wayfire-altf4-close.done"

    def _run(self, *args: str) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        env.update({"HOME": str(self.home)})
        env.pop("XDG_CONFIG_HOME", None)
        env.pop("XDG_STATE_HOME", None)
        proc = subprocess.run(
            [sys.executable, str(MIGRATE), *args],
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=30,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        return proc

    def test_old_defaults_are_migrated_to_current_skel_byte_for_byte(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self.ini.chmod(0o600)
        proc = self._run()
        self.assertEqual(self.ini.read_bytes(), SKEL_WAYFIRE.read_bytes())
        self.assertEqual(self.ini.stat().st_mode & 0o777, 0o600)
        self.assertTrue(self.marker.exists())
        self.assertIn("binding_kill_app", proc.stdout)
        self.assertIn("close_top_view", proc.stdout)
        self.assertEqual(list(self.config.glob(".wayfire.ini.*")), [])

    def test_custom_values_are_left_untouched(self) -> None:
        original = (
            b"[core]\nplugins = command\nclose_top_view = <super> KEY_W\n\n"
            b"[command]\nbinding_kill_app = <ctrl> <alt> KEY_K\ncommand_kill_app = kanso-kill-app\n"
        )
        self.ini.write_bytes(original)
        self._run()
        self.assertEqual(self.ini.read_bytes(), original)
        self.assertTrue(self.marker.exists())

    def test_close_binding_not_extended_when_alt_f4_still_bound_elsewhere(self) -> None:
        original = (
            b"[core]\nclose_top_view = <super> KEY_Q\n\n"
            b"[command]\nbinding_kill_app = <alt> KEY_F4 | <super> KEY_K\ncommand_kill_app = kanso-kill-app\n"
        )
        self.ini.write_bytes(original)
        self._run()
        self.assertEqual(self.ini.read_bytes(), original)

    def test_whitespace_crlf_and_other_sections_are_preserved(self) -> None:
        original = (
            b"# my config\r\n[core]\r\nclose_top_view   =   <super>  KEY_Q  \r\nvwidth = 2\r\n\r\n"
            b"[other]\r\nclose_top_view = <super> KEY_Q\r\n"
            b"[command]\r\nbinding_kill_app=<alt> KEY_F4\r\ncommand_kill_app = kanso-kill-app"
        )
        self.ini.write_bytes(original)
        self._run()
        expected = (
            b"# my config\r\n[core]\r\nclose_top_view   =   <super> KEY_Q | <alt> KEY_F4  \r\nvwidth = 2\r\n\r\n"
            b"[other]\r\nclose_top_view = <super> KEY_Q\r\n"
            b"[command]\r\nbinding_kill_app=<super> <shift> KEY_Q\r\ncommand_kill_app = kanso-kill-app"
        )
        self.assertEqual(self.ini.read_bytes(), expected)

    def test_second_run_is_idempotent(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self._run()
        first = self.ini.read_bytes()
        first_mtime = self.ini.stat().st_mtime_ns
        proc = self._run()
        self.assertEqual(self.ini.read_bytes(), first)
        self.assertEqual(self.ini.stat().st_mtime_ns, first_mtime)
        self.assertEqual(proc.stdout, "")
        # Even without the marker, already-migrated values are stable.
        self.marker.unlink()
        self._run()
        self.assertEqual(self.ini.read_bytes(), first)

    def test_marker_prevents_remigrating_a_deliberate_revert(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self._run()
        self.ini.write_bytes(_old_default_config())
        self._run()
        self.assertEqual(self.ini.read_bytes(), _old_default_config())

    def test_missing_file_is_a_noop(self) -> None:
        proc = self._run()
        self.assertFalse(self.ini.exists())
        self.assertFalse(self.marker.exists())
        self.assertEqual(proc.stdout, "")

    def test_symlinked_config_keeps_link_and_updates_target(self) -> None:
        dotfiles = self.home / "dotfiles"
        dotfiles.mkdir()
        target = dotfiles / "wayfire.ini"
        target.write_bytes(_old_default_config())
        self.ini.symlink_to(target)
        self._run()
        self.assertTrue(self.ini.is_symlink())
        self.assertEqual(target.read_bytes(), SKEL_WAYFIRE.read_bytes())
        self.assertEqual(list(dotfiles.glob(".wayfire.ini.*")), [])

    def test_dry_run_does_not_write(self) -> None:
        self.ini.write_bytes(_old_default_config())
        proc = self._run("--dry-run")
        self.assertIn("[DRY-RUN]", proc.stdout)
        self.assertEqual(self.ini.read_bytes(), _old_default_config())
        self.assertFalse(self.marker.exists())

    def test_packaged_and_wired_into_user_session_only(self) -> None:
        self.assertTrue(os.access(MIGRATE, os.X_OK))
        self.assertIn('"${src}/lib/kanso-migrate-user-config.py"', PKGBUILD.read_text(encoding="utf-8"))
        session = KANSO_SESSION.read_text(encoding="utf-8")
        greeter_gate = session.index('if [[ "${_is_greeter}" -eq 0 ]]; then')
        call = session.index("/usr/lib/kanso/kanso-migrate-user-config.py --quiet")
        self.assertLess(greeter_gate, call)
        self.assertLess(call, session.index("/usr/bin/wayfire"))

    def test_migrates_legacy_gtk_css_and_settings_to_live_kanso_themes(self) -> None:
        cfg = self.home / ".config"
        (cfg / "gtk-3.0").mkdir(parents=True, exist_ok=True)
        (cfg / "gtk-4.0").mkdir(parents=True, exist_ok=True)
        (cfg / "kanso").mkdir(parents=True, exist_ok=True)

        legacy_gtk3 = (
            '@import url("../kanso/tokens.css");\n'
            '@import url("../kanso/typography.css");\n'
            '@import url("../kanso/extruded.css");\n'
            "window.background { background-color: @kanso_bg; }\n"
        )
        (cfg / "gtk-3.0" / "gtk.css").write_text(legacy_gtk3, encoding="utf-8")
        (cfg / "gtk-4.0" / "gtk.css").write_text(legacy_gtk3, encoding="utf-8")
        legacy_ini = (
            "[Settings]\n"
            "gtk-theme-name=adw-gtk3-dark\n"
            "gtk-application-prefer-dark-theme=1\n"
            "gtk-font-name=Google Sans 10\n"
        )
        (cfg / "gtk-3.0" / "settings.ini").write_text(legacy_ini, encoding="utf-8")
        (cfg / "gtk-4.0" / "settings.ini").write_text(legacy_ini, encoding="utf-8")

        proc = self._run()
        self.assertEqual(proc.returncode, 0, proc.stderr)

        # User gtk.css no longer freezes tokens.css at PRIORITY_USER
        self.assertNotIn('@import url("../kanso/tokens.css")', (cfg / "gtk-3.0" / "gtk.css").read_text(encoding="utf-8"))
        self.assertNotIn('@import url("../kanso/tokens.css")', (cfg / "gtk-4.0" / "gtk.css").read_text(encoding="utf-8"))
        # Overlay CSS exists in ~/.config/kanso/gtk-{3.0,4.0}.css
        self.assertTrue((cfg / "kanso" / "gtk-3.0.css").is_file())
        self.assertTrue((cfg / "kanso" / "gtk-4.0.css").is_file())
        # settings.ini migrated to Kanso-a-dark with prefer-dark=0
        gtk3_ini = (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8")
        self.assertIn("gtk-theme-name=Kanso-a-dark\n", gtk3_ini)
        self.assertIn("gtk-application-prefer-dark-theme=0\n", gtk3_ini)
        # All 4 theme wrappers installed
        for tname in ("Kanso-a", "Kanso-a-dark", "Kanso-b", "Kanso-b-dark"):
            self.assertTrue((self.home / ".local" / "share" / "themes" / tname / "gtk-3.0" / "gtk.css").is_file())
            self.assertTrue((self.home / ".local" / "share" / "themes" / tname / "gtk-4.0" / "gtk-dark.css").is_file())
        self.assertTrue((self.state / "kanso" / "migrations" / "gtk-live-theme-overlay.done").is_file())

    def test_migrates_legacy_wayfire_blur_opaque_views_from_window_rule(self) -> None:
        (self.config / "kanso").mkdir(parents=True, exist_ok=True)
        (self.config / "kanso" / "theme-state").write_text("light\n", encoding="utf-8")
        legacy_wf = (
            b"[blur]\n"
            b"method = kawase\n"
            b"tint_alpha = 0.00\n\n"
            b"[window-rules]\n"
            b'rule_media_opaque = on created if (app_id contains "mpv" | app_id contains "firefox" | app_id contains "thunar") then set alpha 1.00\n'
        )
        self.ini.write_bytes(legacy_wf)
        proc = self._run()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        migrated = self.ini.read_text(encoding="utf-8")
        self.assertIn(
            'opaque_views = app_id contains "mpv" | app_id contains "firefox" | app_id contains "thunar"\n',
            migrated,
        )
        self.assertIn("opaque_background_color = 0.965 0.965 0.965 1.000\n", migrated)
        self.assertTrue((self.state / "kanso" / "migrations" / "wayfire-blur-opaque-views.done").is_file())
        # Second run is a no-op
        first = self.ini.read_bytes()
        proc2 = self._run()
        self.assertEqual(self.ini.read_bytes(), first)
        self.assertEqual(proc2.stdout, "")


if __name__ == "__main__":
    unittest.main()
