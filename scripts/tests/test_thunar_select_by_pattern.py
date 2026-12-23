#!/usr/bin/env python3
"""Packaging, patch, and styling assertions for Thunar's Select by Pattern modal dialog."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
PATTERN_PATCH = THUNAR_DIR / "select-by-pattern-dialog.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarSelectByPattern(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_select_by_pattern_patch(self) -> None:
        self.assertTrue(PATTERN_PATCH.is_file(), f"Missing {PATTERN_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(PATTERN_PATCH.read_bytes()).hexdigest()

        self.assertIn("'select-by-pattern-dialog.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/select-by-pattern-dialog.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/settings-root-menu.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/select-by-pattern-dialog.patch"'),
        )

    def test_patch_implements_static_quick_picks_examples_and_fixed_options(self) -> None:
        patch_text = PATTERN_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "kanso-pattern-dialog",
            "kanso-pattern-chip",
            "kanso-pattern-example",
            "kanso-pattern-error",
            "ku-dialog-card",
            "ku-dialog-dim",
            "ku-extruded",
            "report_*.pdf",
            "IMG_????.png",
            "*.png, *.txt",
            "Use _regular expression",
            "_Add to current selection",
            "kanso_pattern_category_exts",
            "kanso_pattern_collect_matches",
            "kanso_pattern_classify_file",
            "gtk_label_set_ellipsize",
        ):
            self.assertIn(snippet, patch_text)

    def test_gtk3_css_styles_select_by_pattern_without_active_reflow(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        for snippet in (
            ".kanso-pattern-dialog button.kanso-pattern-chip",
            ".kanso-pattern-dialog button.kanso-pattern-example",
            ".kanso-pattern-dialog .kanso-pattern-footer",
            ".kanso-pattern-dialog .kanso-pattern-error",
            "@kanso_accent_subtle",
            "@kanso_urgent",
        ):
            self.assertIn(snippet, css)
        active_block = css.split(".kanso-pattern-dialog button.kanso-pattern-chip.active {", 1)[1].split("}", 1)[0]
        self.assertNotIn("font-weight", active_block)


if __name__ == "__main__":
    unittest.main()
