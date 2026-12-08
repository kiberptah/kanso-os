#!/usr/bin/env python3
"""Tests verifying Thunar uses compact protruding native per-pane notebook tabs."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
COMPACT_TABS_PATCH = THUNAR_DIR / "compact-notebook-tabs.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "gtk.css"


class TestThunarNativeTabsStyling(unittest.TestCase):
    def test_pkgbuild_uses_upstream_split_view_and_compact_tabs_patch(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        self.assertFalse((THUNAR_DIR / "header-tabs-split-view.patch").exists())
        self.assertFalse((THUNAR_DIR / "tabs-above-toolbar.patch").exists())
        self.assertTrue(COMPACT_TABS_PATCH.is_file())
        digest = hashlib.sha256(COMPACT_TABS_PATCH.read_bytes()).hexdigest()
        self.assertIn("'compact-notebook-tabs.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/compact-notebook-tabs.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

        patch_text = COMPACT_TABS_PATCH.read_text(encoding="utf-8")
        self.assertIn('"tab-expand", FALSE', patch_text)
        self.assertIn("gtk_label_set_width_chars (GTK_LABEL (label), 12);", patch_text)
        self.assertIn("gtk_label_set_max_width_chars (GTK_LABEL (label), 18);", patch_text)

    def test_gtk3_css_applies_protruding_tab_style_to_notebook_tabs(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        self.assertNotIn(".kanso-thunar-titlebar", css)
        for snippet in (
            ".thunar notebook > header {",
            "padding: 3px 4px 0 4px;",
            "border-bottom: 1px solid @kanso_border;",
            ".thunar notebook > header > tabs > tab,",
            ".thunar notebook > header > tabs > tab.reorderable-page {",
            "min-height: 27px;",
            "min-width: 112px;",
            "padding: 0 6px 0 11px;",
            "border: 1px solid transparent;",
            "border-bottom: none;",
            "border-radius: 8px 8px 0 0;",
            "background-color: alpha(@kanso_border_hi, 0.58);",
            "transition: none;",
            ".thunar notebook > header > tabs > tab label {",
            ".thunar notebook > header > tabs > tab button.flat {",
            "border-radius: 5px;",
        ):
            self.assertIn(snippet, css)


if __name__ == "__main__":
    unittest.main()
