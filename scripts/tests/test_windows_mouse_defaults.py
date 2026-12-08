#!/usr/bin/env python3
"""Unit tests for Kanso OS Windows-like default mouse/selection & autoscroll configs."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SKEL_CFG = REPO_ROOT / "configs" / "skel" / ".config"
FIREFOX_PREFS = REPO_ROOT / "configs" / "firefox" / "kanso.js"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
WAYFIRE_PKGBUILD = REPO_ROOT / "packages" / "wayfire" / "PKGBUILD"
PRIMARY_PATCH = REPO_ROOT / "packages" / "wayfire" / "primary-selection.patch"


class TestWindowsMouseDefaults(unittest.TestCase):
    def test_wayfire_disables_primary_selection_by_default(self) -> None:
        wf = configparser.ConfigParser(interpolation=None, strict=False)
        wf.read(SKEL_CFG / "wayfire.ini", encoding="utf-8")
        self.assertEqual(wf.get("input", "primary_selection"), "false")

    def test_gtk3_and_gtk4_disable_primary_paste_by_default(self) -> None:
        for rel in ("gtk-3.0/settings.ini", "gtk-4.0/settings.ini"):
            parser = configparser.ConfigParser(interpolation=None)
            parser.read(SKEL_CFG / rel, encoding="utf-8")
            self.assertEqual(parser.get("Settings", "gtk-enable-primary-paste"), "0", msg=rel)

    def test_foot_disables_primary_selection_and_middle_click_paste(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        raw = (SKEL_CFG / "foot" / "foot.ini").read_text(encoding="utf-8")
        parser.read_string("[__global__]\n" + raw)
        self.assertEqual(parser.get("main", "selection-target"), "none")
        self.assertEqual(parser.get("mouse-bindings", "primary-paste"), "none")

    def test_kanso_input_ini_enables_autoscroll_by_default(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(SKEL_CFG / "kanso" / "input.ini", encoding="utf-8")
        self.assertEqual(parser.get("mouse", "middle_click_autoscroll"), "true")

    def test_chromium_and_electron_flags_enable_middle_click_autoscroll(self) -> None:
        for filename in (
            "chrome-flags.conf",
            "chromium-flags.conf",
            "brave-flags.conf",
            "electron-flags.conf",
            "code-flags.conf",
        ):
            path = SKEL_CFG / filename
            self.assertTrue(path.is_file(), f"Missing {path}")
            lines = [
                line.strip()
                for line in path.read_text(encoding="utf-8").splitlines()
                if line.strip() and not line.strip().startswith("#")
            ]
            self.assertIn("--enable-blink-features=MiddleClickAutoscroll", lines, msg=filename)

    def test_firefox_non_locked_defaults_and_pkgbuild_installation(self) -> None:
        self.assertTrue(FIREFOX_PREFS.is_file(), f"Missing {FIREFOX_PREFS}")
        js = FIREFOX_PREFS.read_text(encoding="utf-8")
        self.assertIn('pref("general.autoScroll", true);', js)
        self.assertIn('pref("middlemouse.paste", false);', js)
        self.assertNotIn("lockPref(", js)

        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -Dm644 "${src}/firefox/kanso.js"', pkgbuild)
        self.assertIn('/usr/lib/firefox/browser/defaults/preferences/kanso.js', pkgbuild)

    def test_wayfire_pkgbuild_applies_primary_selection_patch(self) -> None:
        self.assertTrue(PRIMARY_PATCH.is_file(), f"Missing {PRIMARY_PATCH}")
        pkgbuild = WAYFIRE_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("'primary-selection.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/primary-selection.patch"', pkgbuild)


if __name__ == "__main__":
    unittest.main()
