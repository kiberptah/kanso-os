#!/usr/bin/env python3
"""Tests for Thunar Configure Toolbar drag-and-drop row reordering patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
DRAG_REORDER_PATCH = REPO_ROOT / "packages" / "thunar" / "toolbar-editor-drag-reorder.patch"


def simulate_gtk_list_store_dnd(items: list[str], src_idx: int, insert_idx: int) -> tuple[list[str], int, int]:
    """Mirror GTK3 GtkListStore drag_data_received (insert) + drag_data_delete (remove)."""
    model = list(items)
    dragged = model[src_idx]

    # 1. row-inserted at insert_idx
    model.insert(insert_idx, dragged)
    delete_idx = src_idx + 1 if insert_idx <= src_idx else src_idx

    # 2. row-deleted at delete_idx
    del model[delete_idx]

    # 3. Mapping used by thunar_toolbar_editor_row_deleted
    if insert_idx < delete_idx:
        old_index = delete_idx - 1
        new_index = insert_idx
    else:
        old_index = delete_idx
        new_index = insert_idx - 1

    return model, old_index, new_index


def simulate_toolbar_move(items: list[str], old_index: int, new_index: int) -> list[str]:
    """Mirror thunar_window_toolbar_move_item (remove old_index, insert at new_index)."""
    toolbar = list(items)
    if old_index == new_index:
        return toolbar
    item = toolbar.pop(old_index)
    toolbar.insert(new_index, item)
    return toolbar


class TestThunarToolbarDragReorder(unittest.TestCase):
    def test_pkgbuild_references_patch_and_sha256(self) -> None:
        self.assertTrue(DRAG_REORDER_PATCH.is_file(), f"Missing {DRAG_REORDER_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(DRAG_REORDER_PATCH.read_bytes()).hexdigest()

        self.assertIn("'toolbar-editor-drag-reorder.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/toolbar-editor-drag-reorder.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_enables_reorderable_and_syncs_windows(self) -> None:
        patch_text = DRAG_REORDER_PATCH.read_text(encoding="utf-8")

        self.assertIn("gtk_tree_view_set_reorderable (GTK_TREE_VIEW (toolbar_editor->tree_view), TRUE);", patch_text)
        self.assertIn("thunar_toolbar_editor_row_inserted", patch_text)
        self.assertIn("thunar_toolbar_editor_row_deleted", patch_text)
        self.assertIn("thunar_window_toolbar_move_item", patch_text)
        self.assertIn("toolbar_editor->dnd_insert_index = -1;", patch_text)
        self.assertIn("gtk_tree_view_set_cursor", patch_text)

    def test_dnd_index_mapping_matches_toolbar_move_for_all_pairs(self) -> None:
        items = ["menu", "open-home", "back", "forward", "open-parent", "location-bar", "search"]
        n = len(items)
        for src in range(n):
            for insert_idx in range(n + 1):
                expected_model, old_idx, new_idx = simulate_gtk_list_store_dnd(items, src, insert_idx)
                actual_toolbar = simulate_toolbar_move(items, old_idx, new_idx)
                self.assertEqual(
                    actual_toolbar,
                    expected_model,
                    f"Mismatch dragging src={src} to insert_idx={insert_idx}: old={old_idx}, new={new_idx}",
                )


if __name__ == "__main__":
    unittest.main()
