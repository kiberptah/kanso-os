#!/usr/bin/env python3
"""Unit tests for scripts/lint.py (runs headless with stdlib unittest or pytest)."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import lint  # noqa: E402


def _load_sync_pacman_conf():
    mod_path = REPO_ROOT / "packages" / "kanso-repo-config" / "sync-pacman-conf.py"
    spec = importlib.util.spec_from_file_location("sync_pacman_conf", mod_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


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
            "kanso-launcher",
            "kanso-notifications",
            "kanso-prompter",
            "kanso-switcher",
            "kanso-volume",
            "kanso-calendar",
            "kanso-window-menu",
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

    def test_aur_url_guard_detects_aur_references(self) -> None:
        self.assertTrue(lint.contains_aur_url("https://aur.archlinux.org/paru.git"))
        self.assertTrue(lint.contains_aur_url("https://AUR.ARCHLINUX.ORG/rpc/v5/info"))
        self.assertFalse(lint.contains_aur_url("https://github.com/Morganamilo/paru"))
        self.assertFalse(lint.contains_aur_url("https://codeberg.org/Calamares/calamares"))
        self.assertFalse((REPO_ROOT / "packages" / "aur-packages.txt").exists())

    def test_balanced_css_braces(self) -> None:
        self.assertTrue(lint.check_balanced_braces("window { background: rgba(0, 0, 0, 0.8); /* { */ }"))
        self.assertFalse(lint.check_balanced_braces("window { background: red;"))
        self.assertFalse(lint.check_balanced_braces("window { color: blue; }}"))

    def test_sync_pacman_conf_places_kanso_above_extra_idempotently(self) -> None:
        mod = _load_sync_pacman_conf()
        sample = (
            "[options]\n"
            "#Color\n"
            "#ParallelDownloads = 5\n\n"
            "[core]\n"
            "Include = /etc/pacman.d/mirrorlist\n\n"
            "[extra]\n"
            "Include = /etc/pacman.d/mirrorlist\n\n"
            "#[multilib]\n"
            "#Include = /etc/pacman.d/mirrorlist\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            conf = Path(tmp) / "pacman.conf"
            conf.write_text(sample, encoding="utf-8")
            self.assertTrue(mod.sync_pacman_conf(conf))
            updated = conf.read_text(encoding="utf-8")
            self.assertIn("Color\n", updated)
            self.assertIn("ParallelDownloads = 5\n", updated)
            self.assertIn("[multilib]\nInclude = /etc/pacman.d/kanso-mirrorlist", updated)
            self.assertNotIn("Include = /etc/pacman.d/mirrorlist", updated)
            self.assertLess(
                updated.index("Include = /etc/pacman.d/kanso-repo.conf"),
                updated.index("[extra]"),
            )
            # Second run must be a no-op
            self.assertFalse(mod.sync_pacman_conf(conf))


if __name__ == "__main__":
    unittest.main()
