#!/usr/bin/env python3
"""Tests for Thunar empty-space context menu View switcher submenu patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
VIEW_SWITCHER_PATCH = REPO_ROOT / "packages" / "thunar" / "context-menu-view-switcher.patch"


class TestThunarContextMenuViewSwitcher(unittest.TestCase):
    def test_pkgbuild_references_patch_and_sha256(self) -> None:
        self.assertTrue(VIEW_SWITCHER_PATCH.is_file(), f"Missing {VIEW_SWITCHER_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(VIEW_SWITCHER_PATCH.read_bytes()).hexdigest()

        self.assertIn("'context-menu-view-switcher.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/context-menu-view-switcher.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_appends_view_submenu_directly_after_arrange_items(self) -> None:
        patch_text = VIEW_SWITCHER_PATCH.read_text(encoding="utf-8")

        self.assertIn("thunar_window_append_view_switcher_menu", patch_text)
        self.assertIn("THUNAR_WINDOW_ACTION_VIEW_MENU", patch_text)
        self.assertIn("THUNAR_WINDOW_ACTION_VIEW_AS_ICONS", patch_text)
        self.assertIn("THUNAR_WINDOW_ACTION_VIEW_AS_DETAILED_LIST", patch_text)
        self.assertIn("THUNAR_WINDOW_ACTION_VIEW_AS_COMPACT_LIST", patch_text)
        self.assertIn("window->is_searching == TRUE", patch_text)
        # Menubar View menu still passes NULL so it does not duplicate the View switcher
        self.assertIn(
            "thunar_standard_view_append_menu_items_internal (standard_view, menu, accel_group, NULL);",
            patch_text,
        )
        # Empty-space context menu passes THUNAR_WINDOW (window) so View appears right under Arrange Items
        self.assertIn(
            "thunar_standard_view_append_menu_items_internal (standard_view, GTK_MENU (context_menu), NULL, THUNAR_WINDOW (window));",
            patch_text,
        )
        # Empty-space context menu skips subclass append_menu_items ("Configure Columns..." / "Expandable Folders")
        self.assertIn(
            "else if (THUNAR_STANDARD_VIEW_GET_CLASS (standard_view)->append_menu_items != NULL)",
            patch_text,
        )


if __name__ == "__main__":
    unittest.main()
