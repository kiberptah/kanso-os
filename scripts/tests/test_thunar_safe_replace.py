#!/usr/bin/env python3
"""Tests verifying Thunar & portal Save As safe replace / Save as New patch wiring."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
THUNAR_SPEC = THUNAR_DIR / "SPEC.md"
CHOOSER_SRC = THUNAR_DIR / "kanso-chooser.c"
SAFE_REPLACE_PATCH = THUNAR_DIR / "safe-replace-trash.patch"


class TestThunarSafeReplace(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_safe_replace_patch_and_chooser(self) -> None:
        self.assertTrue(SAFE_REPLACE_PATCH.is_file(), f"Missing {SAFE_REPLACE_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")

        patch_digest = hashlib.sha256(SAFE_REPLACE_PATCH.read_bytes()).hexdigest()
        chooser_digest = hashlib.sha256(CHOOSER_SRC.read_bytes()).hexdigest()

        self.assertIn("'safe-replace-trash.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/safe-replace-trash.patch"', pkgbuild)
        self.assertIn(f"'{patch_digest}'", pkgbuild)
        self.assertIn(f"'{chooser_digest}'", pkgbuild)

    def test_chooser_defaults_to_save_as_new_and_trashes_on_replace(self) -> None:
        src = CHOOSER_SRC.read_text(encoding="utf-8")
        for snippet in (
            "RESPONSE_SAVE_AS_NEW",
            "RESPONSE_REPLACE",
            "thunar_util_next_available_numbered_name",
            "G_FILE_ATTRIBUTE_ACCESS_CAN_TRASH",
            '_("Save as _New")',
            "GTK_STYLE_CLASS_SUGGESTED_ACTION",
            "gtk_dialog_set_default_response (GTK_DIALOG (dialog), default_response);",
            "gtk_widget_grab_focus (default_btn);",
            "g_file_trash (existing, NULL, &err)",
            "if (c->invocation != NULL)",
        ):
            self.assertIn(snippet, src)

    def test_patch_covers_numbering_dialog_default_trash_and_search_watch_fix(self) -> None:
        patch = SAFE_REPLACE_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "thunar_util_format_numbered_name",
            "thunar_util_next_available_numbered_name",
            "thunar_g_file_trash_for_replace",
            "target_type == G_FILE_TYPE_DIRECTORY",
            "thunar_g_file_is_trashed (target_file)",
            'gtk_dialog_add_button (GTK_DIALOG (dialog), _("Save as _New"), THUNAR_JOB_RESPONSE_RENAME)',
            "gtk_dialog_set_default_response (GTK_DIALOG (dialog), THUNAR_JOB_RESPONSE_RENAME);",
            "gtk_widget_grab_focus (save_new_button);",
            "_tij_trash_or_delete_file",
            "thunar_tree_view_model_disconnect_file_watches",
        ):
            self.assertIn(snippet, patch)

    def test_spec_documents_safe_save_as_new_and_trash_on_replace(self) -> None:
        spec = THUNAR_SPEC.read_text(encoding="utf-8")
        self.assertIn("Save as New", spec)
        self.assertIn("Trash", spec)


if __name__ == "__main__":
    unittest.main()
