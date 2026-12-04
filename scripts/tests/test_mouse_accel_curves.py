#!/usr/bin/env python3
"""Tests for Kanso OS libinput mouse acceleration curves across Wayfire and kanso-settings."""

from __future__ import annotations

import configparser
import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
WAYFIRE_PKGBUILD = REPO_ROOT / "packages" / "wayfire" / "PKGBUILD"
WAYFIRE_ACCEL_PATCH = REPO_ROOT / "packages" / "wayfire" / "mouse-accel-curves.patch"
SETTINGS_INPUT_CORE = (
    REPO_ROOT / "apps" / "kanso-settings" / "crates" / "kanso-settings-core" / "src" / "input.rs"
)


class TestMouseAccelCurves(unittest.TestCase):
    def test_default_wayfire_ini_keeps_flat_curve_and_current_speed(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(WAYFIRE_INI, encoding="utf-8")

        self.assertEqual(parser["input"]["mouse_accel_profile"], "flat")
        self.assertAlmostEqual(float(parser["input"]["mouse_cursor_speed"]), 0.10, places=4)

    def test_wayfire_pkgbuild_and_patch_b2sum(self) -> None:
        pkgbuild = WAYFIRE_PKGBUILD.read_text(encoding="utf-8")
        patch_bytes = WAYFIRE_ACCEL_PATCH.read_bytes()
        digest = hashlib.blake2b(patch_bytes, digest_size=64).hexdigest()

        self.assertIn("'mouse-accel-curves.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/mouse-accel-curves.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_wayfire_patch_wires_libinput_custom_profile_and_mouse_dpi(self) -> None:
        patch_text = WAYFIRE_ACCEL_PATCH.read_text(encoding="utf-8")

        for token in (
            "HAVE_LIBINPUT_CUSTOM_ACCEL",
            "LIBINPUT_CONFIG_ACCEL_PROFILE_CUSTOM",
            "libinput_config_accel_set_points",
            "LIBINPUT_ACCEL_TYPE_MOTION",
            "libinput_device_get_udev_device",
            "MOUSE_DPI",
            "<value>linear-ramp</value>",
            "<value>progressive</value>",
            "mouse-accel-curves-test.cpp",
        ):
            self.assertIn(token, patch_text)

    def test_wayfire_and_kanso_settings_share_identical_curve_constants(self) -> None:
        patch_text = WAYFIRE_ACCEL_PATCH.read_text(encoding="utf-8")
        core_text = SETTINGS_INPUT_CORE.read_text(encoding="utf-8")

        shared_literals = (
            "150.0",
            "96.0",
            "3.5",
            "0.43",
            "1.07",
            "1.25",
            "4.14",
            "3.86",
            "18.98",
            "40.0",
            "443.75",
            "0.04",
            "0.065",
            "0.25",
            "0.14",
            "1.75",
            "1.60",
            "0.50",
            "0.35",
            "1.80",
            "3.20",
            "0.85",
            "0.70",
            "1.85",
            "5.20",
        )
        for literal in shared_literals:
            self.assertIn(literal, patch_text, f"Wayfire patch missing constant {literal}")
            self.assertIn(literal, core_text, f"kanso-settings-core missing constant {literal}")


if __name__ == "__main__":
    unittest.main()
