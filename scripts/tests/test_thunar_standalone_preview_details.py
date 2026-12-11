#!/usr/bin/env python3
"""Tests verifying Thunar's standalone right-pane preview details patch and Kanso CSS."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
DETAILS_PATCH = THUNAR_DIR / "standalone-preview-details.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarStandalonePreviewDetails(unittest.TestCase):
    def test_pkgbuild_registers_patch_with_matching_sha256(self) -> None:
        self.assertTrue(DETAILS_PATCH.is_file(), f"Missing {DETAILS_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(DETAILS_PATCH.read_bytes()).hexdigest()

        self.assertIn("'standalone-preview-details.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/standalone-preview-details.patch"', pkgbuild
        )
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_scopes_changes_strictly_to_standalone_right_pane(self) -> None:
        patch_text = DETAILS_PATCH.read_text(encoding="utf-8")
        changed_lines = "\n".join(
            line
            for line in patch_text.splitlines()
            if (line.startswith("+") and not line.startswith("+++"))
            or (line.startswith("-") and not line.startswith("---"))
        )

        # Bottom-left embedded preview must remain untouched
        self.assertNotIn("thunar_window_update_embedded_image_preview", changed_lines)
        self.assertNotIn("sidepane_preview_image", changed_lines)

        # Standalone preview symbols, scrollable 28-line text view, and async probe pipeline
        for symbol in (
            "kanso_preview_classify_file",
            "kanso_preview_format_type_subtitle",
            "kanso_preview_format_dimensions_markup",
            "kanso_preview_probe_text",
            "kanso_preview_probe_ffprobe",
            "kanso_preview_probe_pdf",
            "kanso_preview_probe_folder",
            "kanso_standalone_preview_probe_thread",
            "kanso_standalone_preview_render_pixbuf",
            "kanso_standalone_preview_render_file_icon",
            "kanso_standalone_preview_render_multi_icon",
            "kanso_standalone_preview_update_text_height",
            "kanso_standalone_preview_clear_text",
            "kanso_standalone_preview_size_allocate",
            "kanso_standalone_preview_apply_single_meta",
            "right_pane_preview_stack",
            "right_pane_text_frame",
            "right_pane_text_scroll",
            "right_pane_text_view",
            "right_pane_type_label",
            "right_pane_separator",
            "gtk_scrolled_window_set_propagate_natural_height",
            "gtk_scrolled_window_set_max_content_height",
            "line_h * 28 + 20",
            "2 * 1024 * 1024",
        ):
            self.assertIn(symbol, patch_text)

        # All preview pane typography must be >= 1.0rem (system default) — no caption/micro/body-strong
        self.assertIn('"kanso-subheading"', patch_text)
        self.assertIn('"kanso-body"', patch_text)
        self.assertNotIn('"kanso-caption"', changed_lines)
        self.assertNotIn('"kanso-micro"', changed_lines)
        self.assertNotIn('"kanso-body-strong"', changed_lines)

        # Images strictly show Dimensions (with faded hint) + Size, with no EXIF/timestamp bloat
        self.assertIn('<span alpha=\\"55%%\\">%s</span>', patch_text)
        self.assertIn('_("Dimensions")', patch_text)
        self.assertIn('_("Size")', patch_text)
        self.assertIn('_("Lines")', patch_text)
        self.assertIn('_("Pages")', patch_text)
        self.assertIn('_("Resolution")', patch_text)
        self.assertIn('_("Duration")', patch_text)
        self.assertIn('_("Codec")', patch_text)
        self.assertIn('_("Artist")', patch_text)
        self.assertIn('_("Album")', patch_text)
        self.assertIn('_("Format")', patch_text)
        self.assertIn('_("Items")', patch_text)
        self.assertIn('_("Target")', patch_text)
        self.assertIn('_("Total size")', patch_text)
        self.assertIn('_("Breakdown")', patch_text)
        for excluded in (
            '_("Modified")',
            '_("Accessed")',
            '_("Created")',
            '_("Camera")',
            '_("Taken")',
            '_("Permissions")',
            '_("Owner")',
            "exif_data_new",
        ):
            self.assertNotIn(excluded, patch_text)

    def test_gtk3_css_styles_standalone_preview_pane_with_kanso_tokens(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        for snippet in (
            ".thunar .kanso-preview-pane,",
            ".thunar .kanso-preview-container {",
            ".thunar .kanso-preview-image {",
            ".thunar .kanso-preview-text-card {",
            "background-color: @kanso_bg_elevated;",
            "border: 1px solid @kanso_border;",
            ".thunar .kanso-preview-text-scroll,",
            ".thunar .kanso-preview-text-snippet text,",
            ".thunar .kanso-preview-text-snippet.kanso-preview-text-empty,",
            ".thunar .kanso-preview-title {",
            ".thunar .kanso-preview-subtitle {",
            ".thunar .kanso-preview-separator {",
            ".thunar .kanso-preview-meta-key {",
            ".thunar .kanso-preview-meta-value {",
        ):
            self.assertIn(snippet, css)


if __name__ == "__main__":
    unittest.main()
