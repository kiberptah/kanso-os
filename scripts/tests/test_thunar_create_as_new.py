#!/usr/bin/env python3
"""Packaging and job invariants for Thunar's create conflict handling."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest


THUNAR = Path(__file__).resolve().parents[2] / "packages" / "thunar"
PATCH = THUNAR / "create-as-new.patch"


class TestCreateAsNew(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.additions = "\n".join(
            line[1:] for line in PATCH.read_text(encoding="utf-8").splitlines()
            if line.startswith("+") and not line.startswith("+++")
        )

    def test_patch_is_verified_and_applied_after_the_shared_helpers(self) -> None:
        pkgbuild = (THUNAR / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn(f"'{PATCH.name}'", pkgbuild)
        self.assertIn(f"'{hashlib.sha256(PATCH.read_bytes()).hexdigest()}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/safe-replace-trash.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/create-as-new.patch"'),
        )

    def test_enter_selects_the_numbered_alternative(self) -> None:
        self.assertIn('_("Save as _New"), THUNAR_JOB_RESPONSE_RENAME', self.additions)
        self.assertIn("GTK_STYLE_CLASS_SUGGESTED_ACTION", self.additions)
        self.assertIn("gtk_dialog_set_default_response (GTK_DIALOG (message), THUNAR_JOB_RESPONSE_RENAME)", self.additions)
        self.assertIn("gtk_widget_grab_focus (button)", self.additions)
        self.assertIn("thunar_util_format_numbered_name (name, *step, directory)", self.additions)

    def test_create_jobs_never_unlink_or_truncate_on_conflict(self) -> None:
        for operation in (
            "g_file_create (target, G_FILE_CREATE_NONE",
            "g_file_make_directory (target",
            "g_file_make_symbolic_link (target",
            "G_FILE_QUERY_INFO_NOFOLLOW_SYMLINKS",
            "G_FILE_ATTRIBUTE_ACCESS_CAN_TRASH",
            "G_FILE_ATTRIBUTE_ID_FILE",
            "G_FILE_ATTRIBUTE_ETAG_VALUE",
            "response == THUNAR_JOB_RESPONSE_REPLACE && can_replace",
            "thunar_g_file_matches_confirmation (requested, info, cancel, error)",
            "thunar_g_file_trash_for_replace (source, requested, cancel, error)",
        ):
            self.assertIn(operation, self.additions)
        self.assertNotRegex(self.additions, r"\b(?:g_file_replace|g_file_delete|_tij_delete_file|g_remove|unlink)\s*\(")
        self.assertLess(
            self.additions.index("thunar_g_file_matches_confirmation"),
            self.additions.index("thunar_g_file_trash_for_replace"),
        )

    def test_undo_and_selection_receive_only_successful_destinations(self) -> None:
        self.assertIn("thunar_job_operation_add (operation, template_file, target)", self.additions)
        self.assertIn("thunar_job_new_files (job, created)", self.additions)
        self.assertIn("thunar_job_operation_add (operation, sp->data, real_target_file)", self.additions)
        self.assertIn("thunar_job_new_files (job, new_files_list)", self.additions)
        self.assertNotIn("thunar_job_new_files (job, file_list)", self.additions)


if __name__ == "__main__":
    unittest.main()
