#!/usr/bin/env python3
"""Tests verifying Thunar's drag-to-search and Details Name-column separator patches."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
DRAG_SEARCH_PATCH = THUNAR_DIR / "drag-to-search.patch"
NAME_SEP_PATCH = THUNAR_DIR / "details-name-column-separator.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarDragSearchAndNameSeparator(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_both_patches(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")

        for patch_path in (DRAG_SEARCH_PATCH, NAME_SEP_PATCH):
            self.assertTrue(patch_path.is_file(), f"Missing {patch_path}")
            digest = hashlib.sha256(patch_path.read_bytes()).hexdigest()
            self.assertIn(f"'{patch_path.name}'", pkgbuild)
            self.assertIn(f'patch -Np1 -i "${{srcdir}}/{patch_path.name}"', pkgbuild)
            self.assertIn(f"'{digest}'", pkgbuild)

        # Ordering guards against dependent patches
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/path-auto-search.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/drag-to-search.patch"'),
        )
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/location-outside-click-cancel.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/details-name-column-separator.patch"'),
        )

    def test_drag_to_search_patch_invariants(self) -> None:
        text = DRAG_SEARCH_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_window_extract_drag_search_name",
            "thunar_window_setup_search_drop_target",
            "GDK_ACTION_COPY",
            "gtk_drag_finish (context, success, FALSE, timestamp)",
            "thunar_window_setup_search_drop_target (buttons->filler_widget)",
            "kanso_path_entry_drag_data_received",
            "if (window->is_searching)",
        ):
            self.assertIn(snippet, text)

    def test_name_column_separator_patch_invariants(self) -> None:
        text = NAME_SEP_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_details_view_has_visible_column_after",
            "thunar_details_view_draw_name_separator",
            '"kanso_subtle_border"',
            "THUNAR_COLUMN_NAME",
            'g_signal_connect_after (details_view->tree_view, "draw"',
        ):
            self.assertIn(snippet, text)

    def test_gtk3_css_has_drop_active_for_search_and_entry(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        self.assertIn(".thunar toolbar toolbutton button:drop(active)", css)
        self.assertIn(".thunar .location-bar entry:drop(active)", css)


if __name__ == "__main__":
    unittest.main()
