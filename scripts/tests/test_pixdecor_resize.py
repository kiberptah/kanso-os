#!/usr/bin/env python3
"""Tests for pixdecor configurable 8px resize collider and top rounded-corner grab zones."""

from __future__ import annotations

import configparser
import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
PIXDECOR_PKGBUILD = REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD"
RESIZE_PATCH = REPO_ROOT / "packages" / "pixdecor" / "resize-handle-size.patch"


class TestPixdecorResizeHandleSize(unittest.TestCase):
    def test_wayfire_ini_matches_8px_resize_collider_inside_shadow_margin(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(WAYFIRE_INI, encoding="utf-8")

        border_size = int(parser["pixdecor"]["border_size"])
        resize_handle_size = int(parser["pixdecor"]["resize_handle_size"])
        shadow_radius = int(parser["pixdecor"]["shadow_radius"])

        self.assertEqual(border_size, 1)
        self.assertEqual(resize_handle_size, 8)
        # Invisible outer grab zone (resize_handle_size - border_size = 7px) must fit
        # cleanly inside the shadow margin (shadow_radius * 2 = 8px).
        self.assertLessEqual(resize_handle_size - border_size, shadow_radius * 2)

    def test_pixdecor_pkgbuild_and_patch_checksum(self) -> None:
        pkgbuild = PIXDECOR_PKGBUILD.read_text(encoding="utf-8")
        patch_bytes = RESIZE_PATCH.read_bytes()
        digest = hashlib.sha256(patch_bytes).hexdigest()

        self.assertIn("'resize-handle-size.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/resize-handle-size.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_resize_handle_patch_exposes_option_and_corner_grab(self) -> None:
        patch_text = RESIZE_PATCH.read_text(encoding="utf-8")

        self.assertIn('<option name="resize_handle_size" type="int">', patch_text)
        self.assertIn("<default>8</default>", patch_text)
        self.assertIn("#define MIN_RESIZE_HANDLE_SIZE 8", patch_text)
        self.assertIn("get_min_resize_handle_size", patch_text)
        self.assertIn("resize_handle_size.set_callback", patch_text)
        self.assertIn("top_rounded_corner_resize_edges", patch_text)
        self.assertIn("std::max(0.0, r - (min_resize_handle", patch_text)


if __name__ == "__main__":
    unittest.main()
