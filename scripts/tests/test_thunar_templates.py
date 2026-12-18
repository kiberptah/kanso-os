#!/usr/bin/env python3
"""Tests verifying default Thunar Create Document templates and zero-byte template icons."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
TEMPLATE_ICON_PATCH = THUNAR_DIR / "template-zerosize-icon.patch"
CREATE_EXT_LABEL_PATCH = THUNAR_DIR / "create-dialog-extension-label.patch"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
TEXT_TEMPLATE = REPO_ROOT / "configs" / "templates" / "Text File.txt"


class TestThunarTemplates(unittest.TestCase):
    def test_default_text_file_template_is_empty_and_packaged(self) -> None:
        self.assertTrue(TEXT_TEMPLATE.is_file(), f"Missing {TEXT_TEMPLATE}")
        self.assertEqual(TEXT_TEMPLATE.read_bytes(), b"")
        # Never ship Templates/ under /etc/skel (breaks xdg-user-dirs localization).
        self.assertFalse((REPO_ROOT / "configs" / "skel" / "Templates").exists())

        desktop_pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -dm755 "${pkgdir}/usr/share/kanso/templates"', desktop_pkgbuild)
        self.assertIn('cp -a "${src}/templates/." "${pkgdir}/usr/share/kanso/templates/"', desktop_pkgbuild)

    def test_pkgbuild_includes_and_verifies_template_zerosize_icon_patch(self) -> None:
        self.assertTrue(TEMPLATE_ICON_PATCH.is_file(), f"Missing {TEMPLATE_ICON_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(TEMPLATE_ICON_PATCH.read_bytes()).hexdigest()

        self.assertIn("'template-zerosize-icon.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/template-zerosize-icon.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_resolves_zerosize_templates_and_distinguishes_empty_file(self) -> None:
        patch_text = TEMPLATE_ICON_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_util_get_template_content_type",
            'g_content_type_equals (content_type, "application/x-zerosize")',
            "g_content_type_guess (basename, NULL, 0, NULL)",
            "gtk_icon_theme_lookup_by_gicon_for_scale",
            'gtk_icon_theme_has_icon (icon_theme, "application-x-zerosize")',
            '"application/x-zerosize"',
        ):
            self.assertIn(snippet, patch_text)

    def test_pkgbuild_includes_and_verifies_create_dialog_extension_label_patch(self) -> None:
        self.assertTrue(CREATE_EXT_LABEL_PATCH.is_file(), f"Missing {CREATE_EXT_LABEL_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(CREATE_EXT_LABEL_PATCH.read_bytes()).hexdigest()

        self.assertIn("'create-dialog-extension-label.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/create-dialog-extension-label.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

        patch_text = CREATE_EXT_LABEL_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_util_str_get_extension (filename)",
            'g_strcmp0 (content_type, "inode/directory") != 0',
            "gtk_label_new (locked_ext)",
            '"dim-label"',
            "gtk_size_group_new (GTK_SIZE_GROUP_VERTICAL)",
            "g_ascii_strcasecmp",
        ):
            self.assertIn(snippet, patch_text)


if __name__ == "__main__":
    unittest.main()
