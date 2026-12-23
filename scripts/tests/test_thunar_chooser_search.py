#!/usr/bin/env python3
"""Packaging and patch assertions for Thunar's Open With / Set Default Application search."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
SEARCH_PATCH = THUNAR_DIR / "chooser-dialog-search.patch"


class TestThunarChooserSearch(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_chooser_search_patch(self) -> None:
        self.assertTrue(SEARCH_PATCH.is_file(), f"Missing {SEARCH_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SEARCH_PATCH.read_bytes()).hexdigest()

        self.assertIn("'chooser-dialog-search.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/chooser-dialog-search.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/scrollbar-drag.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/chooser-dialog-search.patch"'),
        )

    def test_patch_covers_filter_empty_state_and_child_iter_conversion(self) -> None:
        patch_text = SEARCH_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "gtk_search_entry_new",
            "gtk_tree_model_filter_new",
            "thunar_chooser_dialog_filter_visible_func",
            "thunar_chooser_dialog_apply_filter",
            "thunar_chooser_dialog_search_key_press_event",
            "gtk_tree_model_filter_convert_iter_to_child_iter",
            "No matching applications",
            "C_lear Search",
        ):
            self.assertIn(snippet, patch_text)


if __name__ == "__main__":
    unittest.main()
