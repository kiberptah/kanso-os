#!/usr/bin/env python3
"""Tests for Thunar CSD header-integrated tab bar and unified split-view model."""

from __future__ import annotations

from dataclasses import dataclass, field
import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
HEADER_TABS_PATCH = REPO_ROOT / "packages" / "thunar" / "header-tabs-split-view.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "gtk.css"


@dataclass
class UnifiedSplitModel:
    """Pure Python mirror of the unified tab + split-view transitions in thunar-window.c."""

    tabs: list[str] = field(default_factory=lambda: ["T0"])
    split_active: bool = False
    left_view: str | None = "T0"
    right_view: str | None = None
    selected_col: str = "left"  # "left" | "right"
    window_closed: bool = False

    @property
    def active_view(self) -> str | None:
        if self.split_active and self.selected_col == "right":
            return self.right_view
        return self.left_view

    def toggle_split_view(self, new_tab_id: str) -> None:
        if self.split_active:
            keep = self.active_view
            self.split_active = False
            self.selected_col = "left"
            self.left_view = keep
            self.right_view = None
        else:
            prev_idx = self.tabs.index(self.left_view) if self.left_view in self.tabs else len(self.tabs) - 1
            self.tabs.insert(prev_idx + 1, new_tab_id)
            self.split_active = True
            self.right_view = new_tab_id
            self.selected_col = "left"

    def focus_column(self, col: str) -> None:
        if self.split_active and col in ("left", "right"):
            self.selected_col = col

    def activate_tab(self, tab_id: str) -> None:
        if tab_id not in self.tabs:
            return
        if not self.split_active:
            self.left_view = tab_id
            return
        cur_sel = self.left_view if self.selected_col == "left" else self.right_view
        cur_other = self.right_view if self.selected_col == "left" else self.left_view
        if tab_id == cur_sel:
            return
        if tab_id == cur_other:
            self.left_view, self.right_view = self.right_view, self.left_view
            return
        if self.selected_col == "left":
            self.left_view = tab_id
        else:
            self.right_view = tab_id

    def close_tab(self, tab_id: str) -> None:
        if tab_id not in self.tabs:
            return
        if len(self.tabs) <= 1:
            self.tabs.clear()
            self.left_view = None
            self.right_view = None
            self.split_active = False
            self.window_closed = True
            return

        idx = self.tabs.index(tab_id)
        self.tabs.pop(idx)

        if self.split_active:
            if len(self.tabs) < 2:
                self.split_active = False
                self.selected_col = "left"
                self.left_view = self.tabs[0]
                self.right_view = None
                return
            if tab_id in (self.left_view, self.right_view):
                closed_left = tab_id == self.left_view
                other = self.right_view if closed_left else self.left_view
                replacement = None
                for j in range(idx, len(self.tabs)):
                    if self.tabs[j] != other:
                        replacement = self.tabs[j]
                        break
                if replacement is None:
                    for j in range(min(idx, len(self.tabs)) - 1, -1, -1):
                        if self.tabs[j] != other:
                            replacement = self.tabs[j]
                            break
                assert replacement is not None
                if closed_left:
                    self.left_view = replacement
                else:
                    self.right_view = replacement
        elif tab_id == self.left_view:
            self.left_view = self.tabs[min(idx, len(self.tabs) - 1)]

    def open_tab(self, tab_id: str, switch: bool = True, append_end: bool = True) -> None:
        if append_end or self.active_view not in self.tabs:
            self.tabs.append(tab_id)
        else:
            self.tabs.insert(self.tabs.index(self.active_view) + 1, tab_id)
        if switch:
            self.activate_tab(tab_id)


class TestThunarHeaderTabsSplitView(unittest.TestCase):
    def test_pkgbuild_references_patch_and_sha256(self) -> None:
        self.assertTrue(HEADER_TABS_PATCH.is_file(), f"Missing {HEADER_TABS_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(HEADER_TABS_PATCH.read_bytes()).hexdigest()

        self.assertIn("'header-tabs-split-view.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/header-tabs-split-view.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_implements_csd_header_and_unified_split_view(self) -> None:
        patch_text = HEADER_TABS_PATCH.read_text(encoding="utf-8")

        for symbol in (
            "thunar_window_load_pixdecor_chrome",
            "thunar_window_header_bar_create",
            "thunar_window_header_bar_draw",
            "thunar_window_swap_split_views",
            "thunar_window_activate_tab_view",
            "thunar_window_disable_split_view_keep_tabs",
            "thunar_window_pick_next_split_replacement",
            "thunar_window_close_tab_view",
            "thunar_window_detach_tab_view",
            "thunar_window_header_tabs_drag_update",
            "gtk_window_set_titlebar (GTK_WINDOW (window), window->header_bar);",
            "kanso-header-drag-spacer",
            "kanso-thunar-titlebar",
            "left_pad = (window->chrome_corner_radius > 0) ? CLAMP (window->chrome_corner_radius, 8, 40) : 8;",
        ):
            self.assertIn(symbol, patch_text)

    def test_gtk3_css_styles_header_tabs_and_flush_window_controls(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        for snippet in (
            "window.thunar.csd decoration {",
            "window.thunar.csd.maximized decoration,",
            "window.thunar.csd > .titlebar.kanso-thunar-titlebar,",
            ".kanso-thunar-titlebar .kanso-tab-bar-outer {",
            "margin: 6px 0 3px 0;",
            ".kanso-thunar-titlebar .kanso-tab {",
            "border: 1px solid transparent;",
            "border-radius: 8px;",
            "window.thunar.split-view-active .kanso-thunar-titlebar .kanso-tab.active {",
            "window.thunar.split-view-active .kanso-thunar-titlebar .kanso-tab.split-other {",
            ".kanso-thunar-titlebar button.kanso-new-tab-btn {",
            ".kanso-thunar-titlebar button.kanso-win-btn.kanso-win-close {",
            "border-radius: 0 19px 0 0;",
        ):
            self.assertIn(snippet, css)

    def test_split_view_opens_new_tab_and_syncs_column_focus(self) -> None:
        m = UnifiedSplitModel()
        m.toggle_split_view("T1")
        self.assertTrue(m.split_active)
        self.assertEqual(m.tabs, ["T0", "T1"])
        self.assertEqual((m.left_view, m.right_view), ("T0", "T1"))
        self.assertEqual(m.active_view, "T0")

        m.focus_column("right")
        self.assertEqual(m.active_view, "T1")
        m.focus_column("left")
        self.assertEqual(m.active_view, "T0")

    def test_clicking_other_column_tab_swaps_columns(self) -> None:
        m = UnifiedSplitModel()
        m.toggle_split_view("T1")
        self.assertEqual((m.left_view, m.right_view, m.selected_col), ("T0", "T1", "left"))

        # Click T1 (currently open in right column) while left column is selected -> swap!
        m.activate_tab("T1")
        self.assertEqual((m.left_view, m.right_view, m.selected_col), ("T1", "T0", "left"))
        self.assertEqual(m.active_view, "T1")

        # Focus right column (showing T0), then click T1 (in left column) -> swap again!
        m.focus_column("right")
        self.assertEqual(m.active_view, "T0")
        m.activate_tab("T1")
        self.assertEqual((m.left_view, m.right_view, m.selected_col), ("T0", "T1", "right"))
        self.assertEqual(m.active_view, "T1")

    def test_closing_split_tab_moves_to_next_and_last_tab_disables_split(self) -> None:
        m = UnifiedSplitModel()
        m.toggle_split_view("T1")
        m.focus_column("right")
        m.open_tab("T2", switch=True, append_end=True)
        # Tabs: [T0, T1, T2], left=T0, right=T2 (selected)
        self.assertEqual((m.tabs, m.left_view, m.right_view), (["T0", "T1", "T2"], "T0", "T2"))

        # Close active split tab T2 (at end) -> moves right column to T1 (skipping T0 in left)
        m.close_tab("T2")
        self.assertTrue(m.split_active)
        self.assertEqual((m.tabs, m.left_view, m.right_view), (["T0", "T1"], "T0", "T1"))

        # Add T2 at end, focus left (T0), close T0 -> moves left column forward to T2 (skipping T1)
        m.open_tab("T2", switch=False, append_end=True)
        m.focus_column("left")
        m.close_tab("T0")
        self.assertTrue(m.split_active)
        self.assertEqual((m.tabs, m.left_view, m.right_view), (["T1", "T2"], "T2", "T1"))

        # Closing one of the last two tabs leaves 1 tab -> automatically disables split view
        m.close_tab("T2")
        self.assertFalse(m.split_active)
        self.assertEqual((m.tabs, m.left_view, m.right_view, m.selected_col), (["T1"], "T1", None, "left"))

    def test_disabling_split_view_preserves_all_tabs(self) -> None:
        m = UnifiedSplitModel()
        m.toggle_split_view("T1")
        m.open_tab("T2", switch=True, append_end=True)
        m.focus_column("right")
        m.toggle_split_view("unused")
        self.assertFalse(m.split_active)
        self.assertEqual(m.tabs, ["T0", "T1", "T2"])
        self.assertEqual(m.active_view, "T1")


if __name__ == "__main__":
    unittest.main()
