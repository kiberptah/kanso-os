#!/usr/bin/env python3
"""Tests verifying Thunar's Preferences dialog exposes confirmation & prompt toggles."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
CONFIRM_PATCH = THUNAR_DIR / "preferences-confirmations.patch"


class TestThunarPreferencesConfirmations(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_preferences_confirmations_patch(self) -> None:
        self.assertTrue(CONFIRM_PATCH.is_file(), f"Missing {CONFIRM_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(CONFIRM_PATCH.read_bytes()).hexdigest()

        self.assertIn("'preferences-confirmations.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/preferences-confirmations.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_multi_tab_dialog_uses_packaged_kanso_controls(self) -> None:
        patch = THUNAR_DIR / "close-tabs-dialog.patch"
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn(f"'{patch.name}'", pkgbuild)
        self.assertIn(f'patch -Np1 -i "${{srcdir}}/{patch.name}"', pkgbuild)
        self.assertIn(hashlib.sha256(patch.read_bytes()).hexdigest(), pkgbuild)

        source = patch.read_text(encoding="utf-8")
        styles = (REPO_ROOT / "apps/kanso-ui/src/components.css").read_text(encoding="utf-8")
        for role in ("ku-dialog-card", "ku-dialog-dim", "ku-indicator", "ku-extruded",
                     "ku-secondary", "ku-destructive"):
            self.assertIn(f'"{role}"', source)
            self.assertIn(f".{role}", styles)
        desktop = (REPO_ROOT / "packages/kanso-desktop-config/PKGBUILD").read_text(encoding="utf-8")
        for sheet in ("dialog.css", "dialog-dark.css"):
            self.assertIn(f"kanso/ui/{sheet}", source)
            self.assertIn(f"$ui/{sheet}", desktop)

    def test_patch_exposes_all_hidden_confirmation_and_prompt_preferences(self) -> None:
        patch_text = CONFIRM_PATCH.read_text(encoding="utf-8")
        for snippet in (
            '"misc-confirm-close-multiple-tabs"',
            '"misc-confirm-move-to-trash"',
            '"misc-show-about-templates"',
            'Confirm closing windows or split panes with multiple tabs',
            'Confirmations and Prompts',
            'Confirm moving files and folders to trash',
            'Show help message when opening the Templates folder',
            'G_BINDING_BIDIRECTIONAL | G_BINDING_SYNC_CREATE',
        ):
            self.assertIn(snippet, patch_text)


if __name__ == "__main__":
    unittest.main()
