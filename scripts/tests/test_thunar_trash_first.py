#!/usr/bin/env python3
"""Protect Thunar's deletion and history paths between isolated UI runs."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest


THUNAR = Path(__file__).resolve().parents[2] / "packages" / "thunar"
PATCH = THUNAR / "trash-first-delete.patch"


def additions(component: str) -> str:
    """Limit checks to the new code in a single upstream source file."""
    section = PATCH.read_text(encoding="utf-8").split(f"+++ b/thunar/thunar-{component}.c\n", 1)[1]
    lines = section.split("\n--- a/", 1)[0].splitlines()
    return "\n".join(line[1:] for line in lines if line.startswith("+"))


class TestThunarTrashFirst(unittest.TestCase):
    def test_patch_verified_after_creation_and_transfer_changes(self) -> None:
        pkgbuild = (THUNAR / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn(f"'{PATCH.name}'", pkgbuild)
        self.assertIn(f"'{hashlib.sha256(PATCH.read_bytes()).hexdigest()}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/create-as-new.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/trash-first-delete.patch"'),
        )

    def test_plain_delete_never_escalates_mixed_or_unsupported_selections(self) -> None:
        actions = additions("action-manager")
        self.assertIn("!thunar_file_is_trashed (lp->data)", actions)
        self.assertIn("action_mgr->files_all_in_trash = FALSE", actions)
        self.assertIn("|| action_mgr->files_all_in_trash", actions)
        tree = additions("tree-view")
        self.assertNotIn('!thunar_g_vfs_is_uri_scheme_supported ("trash")', tree)
        self.assertIn("!thunar_file_is_root (file)", tree)
        app = additions("application")
        self.assertIn("!permanently && !thunar_file_can_be_trashed (lp->data)", app)
        self.assertIn("else if (warn || n_skipped > 0)", app)
        self.assertNotIn("permanently = TRUE", app)

    def test_delete_and_empty_trash_share_safe_keyboard_default(self) -> None:
        app = additions("application")
        self.assertEqual(app.count("thunar_application_confirm_permanent (GTK_DIALOG (dialog))"), 2)
        self.assertIn("gtk_dialog_set_default_response (dialog, GTK_RESPONSE_CANCEL)", app)
        self.assertIn("gtk_widget_grab_focus (cancel)", app)
        self.assertIn("GTK_STYLE_CLASS_DESTRUCTIVE_ACTION", app)

    def test_failed_trash_jobs_never_retry_by_permanently_deleting(self) -> None:
        patch = PATCH.read_text(encoding="utf-8")
        self.assertIn("-thunar_job_ask_delete (", patch)
        jobs = additions("io-jobs")
        self.assertIn("if (!g_file_trash (lp->data", jobs)
        self.assertNotRegex(jobs, r"\b(?:_tij_delete_file|g_file_delete|thunar_job_ask_delete)\s*\(")

    def test_undo_and_redo_follow_successful_worker_results(self) -> None:
        operation = additions("job-operation")
        self.assertIn("FALSE, TRUE, THUNAR_OPERATION_LOG_TRASH_UNDO", operation)
        self.assertIn("thunar_application_redo_links", operation)
        history = additions("job-operation-history")
        self.assertIn("!history->job_failed && !exo_job_is_cancelled (job)", history)
        self.assertIn("history->redoing && result == NULL", history)
        self.assertIn("history->lp_redo->data = g_object_ref (result)", history)
        for component in ("io-jobs", "transfer-job"):
            self.assertIn("thunar_job_operation_history_record (EXO_JOB (job), operation)", additions(component))


if __name__ == "__main__":
    unittest.main()
