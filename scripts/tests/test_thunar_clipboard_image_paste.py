#!/usr/bin/env python3
"""Tests verifying Thunar's clipboard raw-image paste patch and PKGBUILD wiring."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
CLIPBOARD_PATCH = THUNAR_DIR / "clipboard-image-paste.patch"


class TestThunarClipboardImagePaste(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_clipboard_image_patch(self) -> None:
        self.assertTrue(CLIPBOARD_PATCH.is_file(), f"Missing {CLIPBOARD_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(CLIPBOARD_PATCH.read_bytes()).hexdigest()

        self.assertIn("'clipboard-image-paste.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/clipboard-image-paste.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_covers_targets_priority_async_save_and_error_handling(self) -> None:
        patch_text = CLIPBOARD_PATCH.read_text(encoding="utf-8")
        for snippet in (
            '"image/png"',
            '"image/webp"',
            '"image/jpeg"',
            '"image/gif"',
            '"image/avif"',
            '"image/jxl"',
            '"image/svg+xml"',
            '"image/tiff"',
            '"image/bmp"',
            "thunar_clipboard_manager_is_image_target",
            "thunar_clipboard_manager_paste_targets_received",
            "thunar_clipboard_manager_image_contents_received",
            "thunar_clipboard_manager_save_image_job",
            "thunar_simple_job_new",
            "g_file_create",
            "G_IO_ERROR_EXISTS",
            "clipboard-%s.%s",
            "clipboard-%s-%u.%s",
            "thunar_job_new_files",
            "Failed to paste image from clipboard",
        ):
            self.assertIn(snippet, patch_text)

        # PNG must be prioritized over JPEG and BMP when multiple image targets exist.
        self.assertLess(patch_text.index('"image/png"'), patch_text.index('"image/jpeg"'))
        self.assertLess(patch_text.index('"image/jpeg"'), patch_text.index('"image/bmp"'))


if __name__ == "__main__":
    unittest.main()
