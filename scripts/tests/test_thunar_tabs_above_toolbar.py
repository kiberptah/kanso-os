#!/usr/bin/env python3
"""Tests verifying Thunar uses native per-pane notebook tabs with Kanso pill tab styling."""

from __future__ import annotations

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "gtk.css"


class TestThunarNativeTabsStyling(unittest.TestCase):
    def test_pkgbuild_uses_upstream_tab_positioning_and_split_view(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        self.assertFalse((THUNAR_DIR / "header-tabs-split-view.patch").exists())
        self.assertFalse((THUNAR_DIR / "tabs-above-toolbar.patch").exists())
        self.assertNotIn("header-tabs-split-view.patch", pkgbuild)
        self.assertNotIn("tabs-above-toolbar.patch", pkgbuild)

    def test_gtk3_css_applies_kanso_pill_tab_style_to_notebook_tabs(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        self.assertNotIn(".kanso-thunar-titlebar", css)
        for snippet in (
            ".thunar notebook > header {",
            ".thunar notebook > header > tabs > tab,",
            ".thunar notebook > header > tabs > tab.reorderable-page {",
            "min-height: 27px;",
            "padding: 0 6px 0 11px;",
            "border: 1px solid transparent;",
            "border-radius: 8px;",
            "background-color: alpha(@kanso_border_hi, 0.58);",
            ".thunar notebook > header > tabs > tab button.flat {",
            "border-radius: 5px;",
        ):
            self.assertIn(snippet, css)


if __name__ == "__main__":
    unittest.main()
