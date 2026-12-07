#!/usr/bin/env python3
"""Tests for Thunar 'Open Terminal Here' custom action and Xfce/Exo terminal helper."""

from __future__ import annotations

import configparser
import hashlib
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

REPO_ROOT = Path(__file__).resolve().parents[2]
UCA_XML = REPO_ROOT / "configs" / "skel" / ".config" / "Thunar" / "uca.xml"
HELPERS_RC = REPO_ROOT / "configs" / "skel" / ".config" / "xfce4" / "helpers.rc"
DESIGN_DOC = REPO_ROOT / "docs" / "custom_arch_wayland_system_plan.md"
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
TERMINAL_MENU_PATCH = REPO_ROOT / "packages" / "thunar" / "terminal-action-menu.patch"

FILE_ONLY_TAGS = (
    "audio-files",
    "image-files",
    "other-files",
    "text-files",
    "video-files",
)


class TestThunarTerminalAction(unittest.TestCase):
    def test_uca_xml_open_terminal_here_directories_only(self) -> None:
        self.assertTrue(UCA_XML.is_file(), f"Missing {UCA_XML}")
        tree = ET.parse(UCA_XML)
        root = tree.getroot()
        self.assertEqual(root.tag, "actions")

        actions = root.findall("action")
        self.assertGreaterEqual(len(actions), 1)

        terminal_actions = [
            action
            for action in actions
            if (action.findtext("name") or "").strip() == "Open Terminal Here"
        ]
        self.assertEqual(len(terminal_actions), 1)
        action = terminal_actions[0]

        # Must appear ONLY on folders and empty space, never on files
        self.assertIsNotNone(action.find("directories"))
        for tag in FILE_ONLY_TAGS:
            self.assertIsNone(
                action.find(tag),
                f"Open Terminal Here must not include <{tag}/> so it never appears on files",
            )

        # Single folder / empty space only (never multi-selection)
        self.assertEqual((action.findtext("range") or "").strip(), "1-1")
        self.assertEqual((action.findtext("patterns") or "").strip(), "*")
        self.assertTrue((action.findtext("unique-id") or "").strip())

        # Must launch foot explicitly inside %f (clicked folder, not parent/current folder)
        command = (action.findtext("command") or "").strip()
        self.assertEqual(command, "foot --working-directory %f")
        self.assertNotIn("%d", command)
        self.assertNotIn("%D", command)
        self.assertNotIn("%F", command)

    def test_xfce_helpers_rc_assigns_foot(self) -> None:
        self.assertTrue(HELPERS_RC.is_file(), f"Missing {HELPERS_RC}")
        raw = HELPERS_RC.read_text(encoding="utf-8")

        # Match libexo-2's parsing behavior: prepends [Default] before reading key file
        parser = configparser.ConfigParser()
        parser.read_string("[Default]\n" + raw)
        self.assertEqual(parser.get("Default", "TerminalEmulator"), "foot")

    def test_design_doc_marks_future_custom_kanso_terminal(self) -> None:
        doc = DESIGN_DOC.read_text(encoding="utf-8")
        self.assertIn("kanso-terminal", doc)
        self.assertIn("Thunar/uca.xml", doc)
        self.assertIn("xfce4/helpers.rc", doc)

    def test_thunar_pkgbuild_references_terminal_menu_patch_and_sha256(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(TERMINAL_MENU_PATCH.read_bytes()).hexdigest()

        self.assertIn("'terminal-action-menu.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/terminal-action-menu.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_terminal_menu_patch_relabels_folder_and_defers_before_properties(self) -> None:
        patch_text = TERMINAL_MENU_PATCH.read_text(encoding="utf-8")

        self.assertIn('"Open Terminal There"', patch_text)
        self.assertIn('"kanso-terminal-action"', patch_text)
        self.assertIn("thunar_action_manager_append_custom_actions_filtered", patch_text)
        self.assertIn("deferred_terminal_items", patch_text)
        self.assertIn("THUNAR_MENU_SECTION_PROPERTIES", patch_text)


if __name__ == "__main__":
    unittest.main()
