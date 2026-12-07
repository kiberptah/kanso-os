#!/usr/bin/env python3
"""Tests for Thunar Configure Toolbar live taskbar-style drag reordering patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
DRAG_REORDER_PATCH = REPO_ROOT / "packages" / "thunar" / "toolbar-editor-drag-reorder.patch"


def compute_target_slot(
    row_heights: list[float],
    orig_idx: int,
    cur_idx: int,
    want_y: float,
    hysteresis: float = 1.5,
) -> int:
    """Mirror thunar_toolbar_editor_drag_recompute_targets slot hysteresis logic."""
    n = len(row_heights)
    drag_h = row_heights[orig_idx]

    def slot_y(slot_idx: int) -> float:
        pos = 0.0
        seen = 0
        for i, h in enumerate(row_heights):
            if i == orig_idx:
                continue
            if seen >= slot_idx:
                break
            pos += h
            seen += 1
        return pos

    centers = [slot_y(i) + drag_h * 0.5 for i in range(n)]
    drag_center = want_y + drag_h * 0.5
    cur = max(0, min(cur_idx, n - 1))

    while cur + 1 < n and drag_center > 0.5 * (centers[cur] + centers[cur + 1]) + hysteresis:
        cur += 1
    while cur > 0 and drag_center < 0.5 * (centers[cur - 1] + centers[cur]) - hysteresis:
        cur -= 1
    return cur


def simulate_live_move(items: list[str], steps: list[int], orig_idx: int) -> list[str]:
    """Mirror incremental live thunar_window_toolbar_move_item updates during drag."""
    toolbar = list(items)
    live_idx = orig_idx
    for target_idx in steps:
        if target_idx != live_idx:
            item = toolbar.pop(live_idx)
            toolbar.insert(target_idx, item)
            live_idx = target_idx
    return toolbar


class TestThunarToolbarDragReorder(unittest.TestCase):
    def test_pkgbuild_references_patch_and_sha256(self) -> None:
        self.assertTrue(DRAG_REORDER_PATCH.is_file(), f"Missing {DRAG_REORDER_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(DRAG_REORDER_PATCH.read_bytes()).hexdigest()

        self.assertIn("'toolbar-editor-drag-reorder.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/toolbar-editor-drag-reorder.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_uses_direct_pointer_spring_drag_and_live_sync(self) -> None:
        patch_text = DRAG_REORDER_PATCH.read_text(encoding="utf-8")

        self.assertIn("gtk_list_box_new ()", patch_text)
        self.assertIn("thunar_toolbar_editor_spring_step", patch_text)
        self.assertIn("thunar_toolbar_editor_list_draw_cb", patch_text)
        self.assertIn("thunar_toolbar_editor_list_motion_cb", patch_text)
        self.assertIn("thunar_toolbar_editor_drag_recompute_targets", patch_text)
        self.assertIn("thunar_toolbar_editor_dispose", patch_text)
        self.assertIn("thunar_window_toolbar_move_item", patch_text)
        self.assertIn("TOOLBAR_EDITOR_SCROLL_EDGE", patch_text)
        self.assertIn("GDK_KEY_Escape", patch_text)

    def test_slot_crossing_and_live_toolbar_sync_including_cancel(self) -> None:
        items = ["menu", "open-home", "back", "forward", "open-parent", "location-bar", "search"]
        heights = [30.0] * len(items)

        # Drag "location-bar" (idx 5) smoothly upward to slot 1, then cancel back to 5
        cur = 5
        visited: list[int] = []
        for y in (150.0, 130.0, 100.0, 70.0, 40.0, 28.0):
            cur = compute_target_slot(heights, orig_idx=5, cur_idx=cur, want_y=y)
            visited.append(cur)
        self.assertEqual(cur, 1)

        moved = simulate_live_move(items, visited, orig_idx=5)
        self.assertEqual(moved, ["menu", "location-bar", "open-home", "back", "forward", "open-parent", "search"])

        # Cancelling moves live_idx back to orig_idx and restores exact initial order
        restored = simulate_live_move(items, [*visited, 5], orig_idx=5)
        self.assertEqual(restored, items)

    def test_drag_downward_to_end(self) -> None:
        items = ["menu", "open-home", "back", "forward", "search"]
        heights = [30.0] * len(items)

        cur = 1
        visited: list[int] = []
        for y in (30.0, 50.0, 80.0, 110.0, 120.0):
            cur = compute_target_slot(heights, orig_idx=1, cur_idx=cur, want_y=y)
            visited.append(cur)
        self.assertEqual(cur, 4)

        moved = simulate_live_move(items, visited, orig_idx=1)
        self.assertEqual(moved, ["menu", "back", "forward", "search", "open-home"])


if __name__ == "__main__":
    unittest.main()
