#!/usr/bin/env python3
"""Keep the Thunar selection menu aligned with Studio and the Trash policy."""

import hashlib
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
THUNAR = ROOT / "packages/thunar"
PATCH = THUNAR / "selection-quick-bar.patch"
STUDIO = ROOT / "apps/kanso-studio/crates/kanso-studio-ui/src/menus.rs"


class TestQuickBar(unittest.TestCase):
    def test_selection_actions_match_studio(self):
        package = (THUNAR / "PKGBUILD").read_text()
        self.assertIn(f"'{hashlib.sha256(PATCH.read_bytes()).hexdigest()}'", package)
        self.assertIn('patch -Np1 -i "${srcdir}/selection-quick-bar.patch"', package)
        actions = re.findall(r'{ THUNAR_ACTION_MANAGER_ACTION_(\w+),\s+"([\w-]+)" }', PATCH.read_text())
        self.assertEqual([name for name, _ in actions], ["CUT", "COPY", "PASTE", "RENAME", "MOVE_TO_TRASH"])
        sample = STUDIO.read_text().split("const QUICK_ACTIONS:", 1)[1].split("];", 1)[0]
        self.assertEqual([icon for _, icon in actions], re.findall(r'\("([\w-]+-symbolic)"', sample))

    def test_quick_bar_respects_special_menus_and_trash(self):
        added = "\n".join(line[1:] for line in PATCH.read_text().splitlines() if line.startswith("+"))
        self.assertIn("menu->type == THUNAR_MENU_TYPE_CONTEXT_STANDARD_VIEW", added)
        self.assertIn("kanso_chooser_mode || !action_mgr->files_are_selected", added)
        self.assertIn("thunar_file_is_trashed (lp->data)", added)
        self.assertIn("THUNAR_ACTION_MANAGER_ACTION_PASTE_INTO_FOLDER", added)
        self.assertIn("G_CALLBACK (thunar_action_manager_action_move_to_trash)", added)
        self.assertNotIn("G_CALLBACK (thunar_action_manager_action_trash_delete)", added)
        self.assertNotIn("G_CALLBACK (thunar_action_manager_action_delete)", added)
