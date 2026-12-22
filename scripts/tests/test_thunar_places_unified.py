#!/usr/bin/env python3
"""Tests verifying Thunar's unified Places reordering, renaming, and removal patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
PLACES_PATCH = THUNAR_DIR / "places-unified-reorder-delete.patch"


class TestThunarPlacesUnified(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_places_patch(self) -> None:
        self.assertTrue(PLACES_PATCH.is_file(), f"Missing {PLACES_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(PLACES_PATCH.read_bytes()).hexdigest()

        self.assertIn("'places-unified-reorder-delete.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/places-unified-reorder-delete.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        # Must apply after kanso-chooser.patch (touches thunar-shortcuts-view.c)
        # and image-preview-auto-switch.patch (touches thunar-preferences.c).
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/kanso-chooser.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/places-unified-reorder-delete.patch"'),
        )
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/image-preview-auto-switch.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/places-unified-reorder-delete.patch"'),
        )

    def test_add_hint_follows_only_the_active_external_gap(self) -> None:
        patch = (THUNAR_DIR / "places-drop-preview.patch").read_text(encoding="utf-8")
        self.assertIn("if (view->gap_source < 0 && (gint) i == view->gap_target)", patch)
        self.assertIn("hint_top = y + gap;", patch)
        self.assertIn('thunar_shortcuts_view_draw_hint (view, cr, width, hint_top, h, _("Add to Places"))', patch)
        self.assertIn("top = row.y >= row.height ? row.y - row.height : row.y + row.height;", patch)

    def test_patch_covers_preferences_model_and_view(self) -> None:
        patch_text = PLACES_PATCH.read_text(encoding="utf-8")
        for snippet in (
            '"places-order"',
            '"places-custom-names"',
            "THUNAR_SHORTCUT_GROUP_PLACES_BUILTINS",
            "THUNAR_SHORTCUT_GROUP_PLACES_ITEMS",
            "thunar_shortcuts_model_reorder_places",
            "thunar_shortcuts_model_save_places_order",
            "thunar_shortcuts_model_save_places_custom_names",
            "thunar_shortcuts_model_find_place_by_location",
            "thunar_shortcuts_model_builtin_reset_index",
            "thunar_shortcuts_model_reset_builtin_position",
            "thunar_shortcuts_view_adjust_drop_highlight",
            "if (mutable)",
        ):
            self.assertIn(snippet, patch_text)


if __name__ == "__main__":
    unittest.main()
