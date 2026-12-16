#!/usr/bin/env python3
"""Unit tests verifying Thunar's draggable standalone side-preview vertical split."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
SPLIT_PATCH = THUNAR_DIR / "standalone-preview-resizable-split.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarStandalonePreviewResizableSplit(unittest.TestCase):
    def test_pkgbuild_registers_patch_in_order_with_matching_sha256(self) -> None:
        self.assertTrue(SPLIT_PATCH.is_file(), f"Missing {SPLIT_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SPLIT_PATCH.read_bytes()).hexdigest()

        self.assertIn("'standalone-preview-resizable-split.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/standalone-preview-resizable-split.patch"',
            pkgbuild,
        )
        self.assertIn(f"'{digest}'", pkgbuild)

        # Must apply after standalone-preview-details.patch and kanso-chooser.patch
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/standalone-preview-details.patch"'),
            pkgbuild.index(
                'patch -Np1 -i "${srcdir}/standalone-preview-resizable-split.patch"'
            ),
        )
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/kanso-chooser.patch"'),
            pkgbuild.index(
                'patch -Np1 -i "${srcdir}/standalone-preview-resizable-split.patch"'
            ),
        )

    def test_patch_invariants_and_isolation(self) -> None:
        patch_text = SPLIT_PATCH.read_text(encoding="utf-8")
        changed_lines = "\n".join(
            line
            for line in patch_text.splitlines()
            if (line.startswith("+") and not line.startswith("+++"))
            or (line.startswith("-") and not line.startswith("---"))
        )

        # Bottom-left embedded preview must remain untouched
        self.assertNotIn("thunar_window_update_embedded_image_preview", changed_lines)
        self.assertNotIn("sidepane_preview_image", changed_lines)

        # Vertical split pane, drawing-area canvas, hi-res decode, persistence, and chooser guard
        for snippet in (
            "PROP_LAST_PREVIEW_SEPARATOR_POSITION",
            '"last-preview-separator-position"',
            "window->right_pane = gtk_paned_new (GTK_ORIENTATION_VERTICAL);",
            "window->right_pane_preview_image = gtk_drawing_area_new ();",
            "kanso-preview-visual-pane",
            "kanso-preview-details-scroll",
            "kanso_standalone_preview_default_split_pos",
            "kanso_standalone_preview_apply_split_position",
            "kanso_standalone_preview_set_details_visible",
            "kanso_standalone_preview_save_paned",
            "kanso_standalone_preview_paned_button_press",
            "kanso_standalone_preview_paned_button_release",
            "kanso_standalone_preview_paned_accept_position",
            "kanso_standalone_preview_paned_cancel_position",
            "kanso_standalone_preview_image_draw",
            "kanso_standalone_preview_image_size_allocate",
            "kanso_standalone_preview_image_scale_changed",
            "kanso_standalone_preview_get_active_pixbuf",
            "kanso_standalone_preview_schedule_hires_probe",
            "GDK_2BUTTON_PRESS",
            "gtk_paned_get_handle_window",
            "if (!window->chooser)",
            "const gint decode_max = 2048;",
        ):
            self.assertIn(snippet, patch_text)

        # Old hard 512x320 caps must be removed in the new patch
        self.assertIn("-  max_w = CLAMP (pane_w - 36, 96, 512);", patch_text)
        self.assertIn("-  max_h = CLAMP ((pane_h * 45) / 100, 140, 320);", patch_text)

    def test_gtk3_css_styles_draggable_preview_split(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        for snippet in (
            ".thunar .kanso-preview-details-scroll,",
            ".thunar .kanso-preview-visual-pane {",
            ".thunar .kanso-preview-details-scroll .kanso-preview-container {",
            ".thunar paned.kanso-preview-pane > separator,",
            ".thunar paned.kanso-preview-pane > separator:hover {",
            ".thunar paned.kanso-preview-pane > separator:selected {",
            "background-image: image(@kanso_border);",
            "background-image: image(@kanso_border_hi);",
            "background-image: image(@kanso_accent);",
        ):
            self.assertIn(snippet, css)


if __name__ == "__main__":
    unittest.main()
