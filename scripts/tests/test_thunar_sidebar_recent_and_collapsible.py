#!/usr/bin/env python3
"""Unit tests for the Thunar Recent Places and collapsible sidebar patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = ROOT / "packages" / "thunar"
PKGBUILD = THUNAR_DIR / "PKGBUILD"
PATCH = THUNAR_DIR / "sidebar-recent-places-and-collapsible.patch"


class TestThunarSidebarRecentAndCollapsiblePatch(unittest.TestCase):
    def test_patch_is_listed_checksummed_and_applied_in_pkgbuild(self) -> None:
        self.assertTrue(PATCH.is_file(), f"Missing patch: {PATCH}")
        pkgbuild_text = PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("'sidebar-recent-places-and-collapsible.patch'", pkgbuild_text)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/sidebar-recent-places-and-collapsible.patch"',
            pkgbuild_text,
        )

        expected_sha = hashlib.sha256(PATCH.read_bytes()).hexdigest()
        source_match = re.search(r"source=\((.*?)\n\)", pkgbuild_text, re.DOTALL)
        sums_match = re.search(r"sha256sums=\((.*?)\n\)", pkgbuild_text, re.DOTALL)
        self.assertIsNotNone(source_match)
        self.assertIsNotNone(sums_match)

        sources = re.findall(r"['\"]([^'\"]+)['\"]", source_match.group(1))
        sums = re.findall(r"'([0-9a-f]{64})'", sums_match.group(1))
        self.assertEqual(len(sources), len(sums), "source=() and sha256sums=() length mismatch")
        idx = sources.index("sidebar-recent-places-and-collapsible.patch")
        self.assertEqual(sums[idx], expected_sha)

    def test_patch_contains_recent_places_and_collapsible_contracts(self) -> None:
        text = PATCH.read_text(encoding="utf-8")

        # Xfconf persistence properties
        self.assertIn('"recent-places"', text)
        self.assertIn('"collapsed-shortcut-groups"', text)

        # Recent section with Recent Files pinned on top + visited folders
        self.assertIn("THUNAR_SHORTCUT_GROUP_RECENT_HEADER", text)
        self.assertIn("THUNAR_SHORTCUT_GROUP_RECENT_FILES", text)
        self.assertIn("THUNAR_SHORTCUT_GROUP_RECENT_FOLDERS", text)
        self.assertIn('_("Recent")', text)
        self.assertIn('_("Recent Files")', text)
        self.assertIn("thunar_shortcuts_model_record_recent_folder_default", text)
        self.assertIn("thunar_shortcuts_model_remove_recent", text)
        self.assertIn("thunar_shortcuts_model_clear_recent", text)

        # Collapsible categories with left-side down/sideways symbolic triangles
        self.assertIn("THUNAR_SHORTCUTS_MODEL_COLUMN_HEADER_ICON", text)
        self.assertIn("THUNAR_SHORTCUTS_MODEL_COLUMN_HEADER_CATEGORY_ICON", text)
        self.assertIn("THUNAR_SHORTCUTS_MODEL_COLUMN_ENABLED", text)
        self.assertIn("PROP_SYMBOLIC_ICONS", text)
        self.assertIn('"pan-down-symbolic"', text)
        self.assertIn('"pan-end-symbolic"', text)
        self.assertIn("GTK_ICON_SIZE_LARGE_TOOLBAR", text)
        self.assertIn('"user-bookmarks"', text)
        self.assertIn('"accessories-clock"', text)
        self.assertIn('"drive-multidisk"', text)
        self.assertIn('"network-server"', text)
        self.assertIn('"user-bookmarks-symbolic"', text)
        self.assertIn('"document-open-recent-symbolic"', text)
        self.assertIn('"drive-multidisk-symbolic"', text)
        self.assertIn('"network-server-symbolic"', text)
        self.assertIn('g_themed_icon_new ("user-home")', text)
        self.assertIn('g_themed_icon_new ("text-x-generic")', text)
        self.assertIn('"xpad", 0, "width", 40', text)
        self.assertIn("thunar_shortcuts_model_is_group_collapsed", text)
        self.assertIn("thunar_shortcuts_model_toggle_group_collapsed", text)

        # Safe text_renderer reference replacing fragile g_list_nth_data(..., 3)
        self.assertIn("view->text_renderer", text)
        self.assertIn("-      renderer = g_list_nth_data (renderers, 3);", text)

        # Context menu actions for Recent entries
        self.assertIn('_("_Add to Places")', text)
        self.assertIn('_("_Remove from Recent")', text)
        self.assertIn('_("_Clear Recent")', text)


if __name__ == "__main__":
    unittest.main()
