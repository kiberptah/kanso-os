#!/usr/bin/env python3
"""Tests verifying Thunar's Details view does not highlight rows while hovering column headers."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
HEADER_HOVER_PATCH = THUNAR_DIR / "details-view-header-hover.patch"


class TestThunarDetailsHeaderHover(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_header_hover_patch(self) -> None:
        self.assertTrue(HEADER_HOVER_PATCH.is_file(), f"Missing {HEADER_HOVER_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(HEADER_HOVER_PATCH.read_bytes()).hexdigest()

        self.assertIn("'details-view-header-hover.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/details-view-header-hover.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        # Must apply after details-view-bottom-space.patch on thunar-details-view.c
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/details-view-bottom-space.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/details-view-header-hover.patch"'),
        )

    def test_patch_filters_unpressed_non_bin_window_motion(self) -> None:
        patch_text = HEADER_HOVER_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_details_view_motion_notify_event",
            "gtk_tree_view_get_bin_window (tree_view)",
            "event->window != bin_window",
            "GDK_BUTTON1_MASK | GDK_BUTTON2_MASK | GDK_BUTTON3_MASK",
            '"motion-notify-event"',
        ):
            self.assertIn(snippet, patch_text)


if __name__ == "__main__":
    unittest.main()
