#!/usr/bin/env python3
"""Unit tests for Thunar shared KansoReorderList and reorderable configuration dialogs."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
PKGBUILD = THUNAR_DIR / "PKGBUILD"
PATCH_FILE = THUNAR_DIR / "reorderable-list-dialogs.patch"
HEADER_FILE = THUNAR_DIR / "kanso-reorder-list.h"
SOURCE_FILE = THUNAR_DIR / "kanso-reorder-list.c"


def simulate_model_move(items: list[str], old_index: int, new_index: int) -> tuple[list[str], list[int]]:
    """Mirror thunar_column_model_move / thunar_uca_model_move shift and GtkTreeModel new_order."""
    n = len(items)
    assert 0 <= old_index < n and 0 <= new_index < n
    result = list(items)
    if old_index == new_index:
        return result, list(range(n))

    moved = result[old_index]
    if old_index < new_index:
        for i in range(old_index, new_index):
            result[i] = result[i + 1]
    else:
        for i in range(old_index, new_index, -1):
            result[i] = result[i - 1]
    result[new_index] = moved

    new_order = list(range(n))
    if old_index < new_index:
        for i in range(old_index, new_index):
            new_order[i] = i + 1
        new_order[new_index] = old_index
    else:
        for i in range(old_index, new_index, -1):
            new_order[i] = i - 1
        new_order[new_index] = old_index

    # Verify GtkTreeModel::rows-reordered invariant: new_list[new_pos] == old_list[new_order[new_pos]]
    for new_pos in range(n):
        assert result[new_pos] == items[new_order[new_pos]], (result, items, new_order)
    return result, new_order


class TestThunarReorderableListDialogs(unittest.TestCase):
    def test_custom_actions_uses_shared_scrollbars(self) -> None:
        patch = (THUNAR_DIR / "scrollbar-drag.patch").read_text(encoding="utf-8")
        chooser = patch.split("+++ b/plugins/thunar-uca/thunar-uca-chooser.c", 1)[1].split("--- a/", 1)[0]
        self.assertIn('#include "thunar/kanso-scrollbars.h"', chooser)
        self.assertIn("kanso_setup_scrollbars (GTK_SCROLLED_WINDOW (uca_chooser->scrolled_window))", chooser)

    def test_pkgbuild_references_files_and_sha256s(self) -> None:
        pkgbuild = PKGBUILD.read_text(encoding="utf-8")
        for path in (PATCH_FILE, HEADER_FILE, SOURCE_FILE):
            self.assertTrue(path.is_file(), f"Missing {path}")
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            self.assertIn(f"'{path.name}'", pkgbuild)
            self.assertIn(f"'{digest}'", pkgbuild)

        # Must apply after toolbar-editor-drag-reorder.patch so its unit test & patch remain intact
        idx_toolbar = pkgbuild.index('patch -Np1 -i "${srcdir}/toolbar-editor-drag-reorder.patch"')
        idx_unified = pkgbuild.index('patch -Np1 -i "${srcdir}/reorderable-list-dialogs.patch"')
        self.assertLess(idx_toolbar, idx_unified)
        self.assertIn("reorder-list.c,reorder-list.h", pkgbuild)
        self.assertIn("rm -f plugins/thunar-uca/thunar-uca.gresource.c", pkgbuild)

    def test_shared_controller_is_plain_c_with_no_gtype_collision(self) -> None:
        src = SOURCE_FILE.read_text(encoding="utf-8")
        hdr = HEADER_FILE.read_text(encoding="utf-8")

        # Must not register a GType because both thunar and thunar-uca.so compile it
        self.assertNotIn("G_DEFINE_TYPE", src)
        self.assertNotIn("g_type_register_static", src)

        # Verify core interaction & visual polish features
        self.assertIn("kanso_reorder_list_attach", hdr)
        self.assertIn("kanso_reorder_list_swap_rows", hdr)
        self.assertIn("kanso_reorder_list_create_grip_icon", hdr)
        self.assertIn("list-drag-handle-symbolic", src)
        self.assertIn('"grabbing"', src)
        self.assertIn('"kanso_border_hi"', src)
        self.assertIn("GDK_KEY_Escape", src)
        self.assertIn("GDK_MOD1_MASK", src)
        self.assertIn("KANSO_REORDER_SCROLL_EDGE", src)

        # Ensure Escape/cancel reverts live state once and never calls drag_recompute_targets
        # with the stale cancelled cursor position.
        finish_body = src.split("kanso_reorder_list_finish_drag (KansoReorderList *controller,", 1)[1]
        finish_body = finish_body.split("\n}\n", 1)[0]
        self.assertNotIn("kanso_reorder_list_drag_recompute_targets", finish_body)

    def test_patch_wires_all_three_dialogs_and_models(self) -> None:
        patch_text = PATCH_FILE.read_text(encoding="utf-8")

        for expected in (
            "--- a/thunar/Makefile.in",
            "thunar-kanso-reorder-list.o",
            "--- a/plugins/thunar-uca/Makefile.in",
            "thunar_uca_la-kanso-reorder-list.lo",
            "--- a/thunar/thunar-toolbar-editor.c",
            "--- a/thunar/thunar-column-model.h",
            "--- a/thunar/thunar-column-model.c",
            "thunar_column_model_move",
            "--- a/thunar/thunar-column-editor.c",
            "gtk_window_set_resizable (GTK_WINDOW (column_editor), TRUE)",
            "--- a/plugins/thunar-uca/thunar-uca-model.h",
            "--- a/plugins/thunar-uca/thunar-uca-model.c",
            "thunar_uca_model_move",
            "--- a/plugins/thunar-uca/thunar-uca-chooser.ui",
            'class="GtkListBox" id="listbox"',
            "--- a/plugins/thunar-uca/thunar-uca-chooser.c",
        ):
            self.assertIn(expected, patch_text)

        self.assertGreaterEqual(patch_text.count("kanso_reorder_list_attach ("), 3)
        self.assertGreaterEqual(patch_text.count("kanso_reorder_list_create_grip_icon ()"), 3)

    def test_model_move_permutations_and_cancel_roundtrip(self) -> None:
        cols = ["Name", "Size", "Size in Bytes", "Type", "Date Modified", "Owner"]

        # Move upward across multiple rows
        moved_up, order_up = simulate_model_move(cols, 4, 1)
        self.assertEqual(moved_up, ["Name", "Date Modified", "Size", "Size in Bytes", "Type", "Owner"])
        self.assertEqual(order_up, [0, 4, 1, 2, 3, 5])

        # Revert (cancel drag) restores exact original order
        reverted, _ = simulate_model_move(moved_up, 1, 4)
        self.assertEqual(reverted, cols)

        # Move downward to end
        moved_down, order_down = simulate_model_move(cols, 0, 5)
        self.assertEqual(moved_down, ["Size", "Size in Bytes", "Type", "Date Modified", "Owner", "Name"])
        self.assertEqual(order_down, [1, 2, 3, 4, 5, 0])

        # Adjacent swap
        adj, adj_order = simulate_model_move(cols, 2, 3)
        self.assertEqual(adj, ["Name", "Size", "Type", "Size in Bytes", "Date Modified", "Owner"])
        self.assertEqual(adj_order, [0, 1, 3, 2, 4, 5])


if __name__ == "__main__":
    unittest.main()
