#!/usr/bin/env python3
"""Tests for Thunar tabs-above-toolbar patch and square-bottom tab styling."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
TABS_PATCH = REPO_ROOT / "packages" / "thunar" / "tabs-above-toolbar.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "gtk.css"


class TestThunarTabsAboveToolbar(unittest.TestCase):
    def test_pkgbuild_references_patch_and_sha256(self) -> None:
        self.assertTrue(TABS_PATCH.is_file(), f"Missing {TABS_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(TABS_PATCH.read_bytes()).hexdigest()

        self.assertIn("'tabs-above-toolbar.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/tabs-above-toolbar.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_places_top_tab_bar_above_location_toolbar(self) -> None:
        patch_text = TABS_PATCH.read_text(encoding="utf-8")

        self.assertIn("gtk_grid_attach (GTK_GRID (window->grid), window->top_tab_bar, 0, 1, 1, 1);", patch_text)
        self.assertIn("gtk_grid_attach (GTK_GRID (window->grid), window->location_toolbar, 0, 2, 1, 1);", patch_text)
        self.assertIn("thunar_window_top_tab_bar_sync", patch_text)
        self.assertIn("thunar_window_top_tab_bar_switch_page", patch_text)
        self.assertIn("thunar_window_top_tab_bar_page_reordered", patch_text)
        self.assertIn("thunar_window_top_tab_bar_button_press_event", patch_text)

    def test_gtk3_css_removes_bottom_corner_roundness(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        self.assertIn("border-radius: 6px 6px 0 0;", css)
        self.assertIn(".thunar notebook.top-tab-bar", css)


if __name__ == "__main__":
    unittest.main()
