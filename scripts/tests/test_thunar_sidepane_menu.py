#!/usr/bin/env python3
"""Packaging, patch, and styling assertions for Thunar's inline left-column menu."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
SIDEPANE_MENU_PATCH = THUNAR_DIR / "sidepane-menu.patch"
SETTINGS_MENU_PATCH = THUNAR_DIR / "settings-root-menu.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarSidepaneMenu(unittest.TestCase):
    def test_pkgbuild_includes_and_verifies_sidepane_menu_patch(self) -> None:
        self.assertTrue(SIDEPANE_MENU_PATCH.is_file(), f"Missing {SIDEPANE_MENU_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SIDEPANE_MENU_PATCH.read_bytes()).hexdigest()

        self.assertIn("'sidepane-menu.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/sidepane-menu.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/chooser-dialog-search.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/sidepane-menu.patch"'),
        )

    def test_patch_uses_inline_revealer_and_vertical_menubar(self) -> None:
        patch_text = SIDEPANE_MENU_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "GTK_REVEALER_TRANSITION_TYPE_SLIDE_DOWN",
            "GTK_PACK_DIRECTION_TTB",
            "kanso-sidepane-menu",
            "kanso-sidepane-menu-item",
            "kanso-sidepane-menu-icon",
            "kanso-sidepane-menu-arrow",
            "kanso-hovered",
            "kanso-submenu-open",
            "enter-notify-event",
            "leave-notify-event",
            "folder-documents-symbolic",
            "document-edit-symbolic",
            "view-reveal-symbolic",
            "go-jump-symbolic",
            "user-bookmarks-symbolic",
            "help-about-symbolic",
            "thunar_window_sidepane_menu_set_open",
            "thunar_window_sidepane_menu_track_submenu",
            "GDK_KEY_Escape",
            "gtk_box_reorder_child",
        ):
            self.assertIn(snippet, patch_text)

    def test_pkgbuild_includes_and_verifies_settings_root_menu_patch(self) -> None:
        self.assertTrue(SETTINGS_MENU_PATCH.is_file(), f"Missing {SETTINGS_MENU_PATCH}")
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SETTINGS_MENU_PATCH.read_bytes()).hexdigest()

        self.assertIn("'settings-root-menu.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/settings-root-menu.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)
        self.assertLess(
            pkgbuild.index('patch -Np1 -i "${srcdir}/sidepane-menu.patch"'),
            pkgbuild.index('patch -Np1 -i "${srcdir}/settings-root-menu.patch"'),
        )

        patch_text = SETTINGS_MENU_PATCH.read_text(encoding="utf-8")
        for snippet in (
            "THUNAR_WINDOW_ACTION_SETTINGS_MENU",
            "thunar_window_update_settings_menu",
            "preferences-system-symbolic",
            'N_ ("_Settings")',
            "GTK_IS_SEPARATOR_MENU_ITEM",
        ):
            self.assertIn(snippet, patch_text)

    def test_gtk3_css_styles_inline_sidepane_menu_with_kanso_tokens(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        for snippet in (
            ".thunar menubar.kanso-sidepane-menu",
            "background-color: @kanso_bg_recessed;",
            ".thunar menubar.kanso-sidepane-menu > menuitem.kanso-sidepane-menu-item",
            ".kanso-hovered",
            ".kanso-submenu-open",
            "image.kanso-sidepane-menu-icon",
            "image.kanso-sidepane-menu-arrow",
        ):
            self.assertIn(snippet, css)


if __name__ == "__main__":
    unittest.main()
