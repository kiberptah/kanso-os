#!/usr/bin/env python3
"""Unit tests for scripts/lint.py (runs headless with stdlib unittest or pytest)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import lint  # noqa: E402


class TestLintGuards(unittest.TestCase):
    def test_forbidden_kde_packages_detected(self) -> None:
        for pkg in (
            "plasma-desktop",
            "plasma-workspace",
            "kf6-kcoreaddons",
            "kio",
            "kwin",
            "kpmcore",
            "calamares",
            "discover",
            "dolphin",
            "sddm",
        ):
            self.assertTrue(lint.is_forbidden_pkg(pkg), f"Expected forbidden: {pkg}")

    def test_forbidden_gnome_packages_detected(self) -> None:
        for pkg in (
            "gnome-shell",
            "gnome-control-center",
            "gnome-software",
            "libadwaita",
            "libadwaita>=1.5",
            "nautilus",
            "file-roller",
            "mutter",
            "gdm",
            "packagekit",
        ):
            self.assertTrue(lint.is_forbidden_pkg(pkg), f"Expected forbidden: {pkg}")

    def test_allowed_kanso_packages_pass(self) -> None:
        for pkg in (
            "wayfire",
            "pixdecor",
            "sfwbar",
            "rofi",
            "swaync",
            "greetd-regreet",
            "pavucontrol",
            "firefox",
            "adw-gtk-theme",
            "thunar",
            "xfce-polkit",
            "wdisplays",
            "kanshi",
            "power-profiles-daemon",
            "plus-jakarta-sans-font",
            "qt6ct",
            "kvantum",
            "btrfs-assistant",
        ):
            self.assertFalse(lint.is_forbidden_pkg(pkg), f"Expected allowed: {pkg}")

    def test_balanced_css_braces(self) -> None:
        self.assertTrue(lint.check_balanced_braces("window { background: rgba(0, 0, 0, 0.8); /* { */ }"))
        self.assertFalse(lint.check_balanced_braces("window { background: red;"))
        self.assertFalse(lint.check_balanced_braces("window { color: blue; }}"))


if __name__ == "__main__":
    unittest.main()
