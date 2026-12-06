#!/usr/bin/env python3
"""Tests for Thunar auto-switching image preview and toolbar preview menu patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_PKGBUILD = REPO_ROOT / "packages" / "thunar" / "PKGBUILD"
PREVIEW_PATCH = REPO_ROOT / "packages" / "thunar" / "image-preview-auto-switch.patch"
THUNAR_XML = (
    REPO_ROOT
    / "configs"
    / "skel"
    / ".config"
    / "xfce4"
    / "xfconf"
    / "xfce-perchannel-xml"
    / "thunar.xml"
)


class TestThunarImagePreviewAutoSwitch(unittest.TestCase):
    def test_pkgbuild_references_patch_and_matches_sha256(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(PREVIEW_PATCH.read_bytes()).hexdigest()

        self.assertIn("'image-preview-auto-switch.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/image-preview-auto-switch.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_adds_auto_switch_pref_and_toolbar_menu(self) -> None:
        patch_text = PREVIEW_PATCH.read_text(encoding="utf-8")

        # Auto-switch preference and maximized-state handler
        self.assertIn('"misc-image-preview-auto-switch"', patch_text)
        self.assertIn("thunar_window_window_state_event", patch_text)
        self.assertIn("GDK_WINDOW_STATE_MAXIMIZED", patch_text)
        self.assertIn("THUNAR_IMAGE_PREVIEW_MODE_STANDALONE", patch_text)
        self.assertIn("THUNAR_IMAGE_PREVIEW_MODE_EMBEDDED", patch_text)

        # Toolbar button to the right of Search and context menu check items
        self.assertIn("search:1,image-preview:1", patch_text)
        self.assertIn("THUNAR_WINDOW_ACTION_IMAGE_PREVIEW_MENU", patch_text)
        self.assertIn("location_toolbar_item_image_preview", patch_text)
        self.assertIn('"_Side Preview"', patch_text)
        self.assertIn('"_Auto-Switch"', patch_text)
        self.assertIn("gtk_check_menu_item_new_with_mnemonic", patch_text)

    def test_default_thunar_xml_enables_auto_switch(self) -> None:
        tree = ET.parse(THUNAR_XML)
        root = tree.getroot()
        props = {
            elem.attrib["name"]: (elem.attrib.get("type"), elem.attrib.get("value"))
            for elem in root.findall("property")
        }

        self.assertEqual(props.get("last-image-preview-visible"), ("bool", "true"))
        self.assertEqual(
            props.get("misc-image-preview-mode"),
            ("string", "THUNAR_IMAGE_PREVIEW_MODE_EMBEDDED"),
        )
        self.assertEqual(props.get("misc-image-preview-auto-switch"), ("bool", "true"))


if __name__ == "__main__":
    unittest.main()
