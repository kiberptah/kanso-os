#!/usr/bin/env python3
"""Unit tests for the Thunar Details (list) view file dragging fix patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = ROOT / "packages" / "thunar"
PKGBUILD = THUNAR_DIR / "PKGBUILD"
PATCH = THUNAR_DIR / "details-view-drag-fix.patch"


class TestThunarDetailsDragPatch(unittest.TestCase):
    def test_patch_is_listed_checksummed_and_applied_in_pkgbuild(self) -> None:
        self.assertTrue(PATCH.is_file(), f"Missing patch: {PATCH}")
        pkgbuild_text = PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("'details-view-drag-fix.patch'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/details-view-drag-fix.patch"', pkgbuild_text)

        expected_sha = hashlib.sha256(PATCH.read_bytes()).hexdigest()
        source_match = re.search(r"source=\((.*?)\n\)", pkgbuild_text, re.DOTALL)
        sums_match = re.search(r"sha256sums=\((.*?)\n\)", pkgbuild_text, re.DOTALL)
        self.assertIsNotNone(source_match)
        self.assertIsNotNone(sums_match)

        sources = re.findall(r"['\"]([^'\"]+)['\"]", source_match.group(1))
        sums = re.findall(r"'([0-9a-f]{64})'", sums_match.group(1))
        self.assertEqual(len(sources), len(sums), "source=() and sha256sums=() length mismatch")
        idx = sources.index("details-view-drag-fix.patch")
        self.assertEqual(sums[idx], expected_sha)

    def test_patch_addresses_all_details_view_drag_failure_modes(self) -> None:
        text = PATCH.read_text(encoding="utf-8")

        # 1. ExoTreeView gtk-site-data block synchronization against lost releases
        self.assertIn("thunar_details_view_sync_exo_dnd_before_press", text)
        self.assertIn("thunar_details_view_button_release_event", text)
        self.assertIn("exo_dnd_blocked", text)
        self.assertIn("exo_dnd_pre_unblocked", text)
        self.assertIn('"gtk-site-data"', text)

        # 2. All data columns share selection handling before Exo sees the press.
        added = "\n".join(line[1:] for line in text.splitlines() if line.startswith("+"))
        self.assertIn("if (!is_selected)", added)
        self.assertNotIn("column == name_column", added)
        self.assertNotIn("column != name_column", added)
        self.assertIn("gtk_widget_set_margin_start", added)
        self.assertIn('"expander-size"', added)
        self.assertIn("thunar_details_view_gutter_event", added)
        self.assertIn("gtk_tree_view_convert_widget_to_bin_window_coords", added)

        # 3. Modifiers still resolve path/column and Ctrl+drag defers deselection
        self.assertIn("ctrl_deselect_path", text)
        self.assertIn("thunar_details_view_suppress_selection_func", text)
        self.assertIn("thunar_details_view_drag_begin", text)

        # 4. Dead cursor_path guard removed from button-press selection path
        self.assertIn("-      if (cursor_path != NULL)", text)

        # 5. Popup release only consumes button 3 and drag-begin flushes throttled selection
        self.assertIn("if (event->button != 3)", text)
        self.assertIn("thunar_standard_view_is_popup_queued", text)
        self.assertIn("_thunar_standard_view_selection_changed (standard_view);", text)

        # 6. Cleanup on tree_view destroy prevents dangling select_function user_data
        self.assertIn("thunar_details_view_tree_view_destroy", text)


if __name__ == "__main__":
    unittest.main()
