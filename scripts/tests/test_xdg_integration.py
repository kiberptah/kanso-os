#!/usr/bin/env python3
"""Regression tests for Kanso OS XDG integration, default terminal, SMB, and SSD TRIM."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
PACKAGES_X86_64 = REPO_ROOT / "archiso" / "packages.x86_64"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
DESKTOP_INSTALL = REPO_ROOT / "packages" / "kanso-desktop-config" / "kanso-desktop-config.install"
ENV_CONF = REPO_ROOT / "configs" / "etc" / "environment.d" / "50-kanso.conf"
MIMEAPPS = REPO_ROOT / "configs" / "etc" / "xdg" / "mimeapps.list"
XDG_TERMINALS = REPO_ROOT / "configs" / "etc" / "xdg" / "xdg-terminals.list"
SESSION_TARGET = REPO_ROOT / "configs" / "etc" / "systemd" / "user" / "kanso-session.target"
USER_PRESET = REPO_ROOT / "configs" / "etc" / "systemd" / "user-preset" / "50-kanso.preset"
AUTOSTART_OVERRIDES = REPO_ROOT / "configs" / "etc" / "systemd" / "user" / "autostart-overrides"
SESSION_BIN = REPO_ROOT / "configs" / "bin" / "kanso-session"
CALAMARES_SERVICES = REPO_ROOT / "calamares" / "modules" / "services-systemd.conf"


class TestXdgIntegration(unittest.TestCase):
    def test_required_xdg_and_smb_packages_in_iso_and_desktop_config(self) -> None:
        iso_pkgs = {
            line.strip()
            for line in PACKAGES_X86_64.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.strip().startswith("#")
        }
        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        for pkg in ("xdg-user-dirs", "xdg-terminal-exec", "gvfs-smb", "webkitgtk-6.0", "webkit2gtk-4.1"):
            self.assertIn(pkg, iso_pkgs, f"{pkg} missing from archiso/packages.x86_64")
            self.assertIn(f"'{pkg}'", pkgbuild, f"{pkg} missing from kanso-desktop-config depends")

    def test_desktop_compatibility_defaults(self) -> None:
        target = PACKAGES_X86_64.read_text(encoding="utf-8").split("# kanso:live-only-begin")[0]
        packages = set(target.splitlines())
        depends = DESKTOP_PKGBUILD.read_text(encoding="utf-8").split("depends=(", 1)[1].split(")", 1)[0]
        runtimes = {
            "qt5-wayland", "libayatana-appindicator", "gvfs-afc", "gvfs-gphoto2",
            "gst-plugins-base", "gst-plugins-good", "gst-plugins-bad", "gst-libav",
            "7zip", "zip", "unzip", "unrar", "steam-devices",
        }
        defaults = {
            "hunspell-en_us", "intel-media-driver", "lib32-mesa",
            "lib32-vulkan-icd-loader", "lib32-vulkan-intel", "lib32-vulkan-radeon",
        }
        self.assertSetEqual((runtimes | defaults) - packages, set())
        for pkg in runtimes:
            self.assertIn(f"'{pkg}'", depends)

    def test_mimeapps_pins_thunar_for_directories(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(MIMEAPPS, encoding="utf-8")
        self.assertEqual(parser["Default Applications"].get("inode/directory"), "thunar.desktop")

    def test_default_terminal_configured_for_xdg_terminal_exec_and_env(self) -> None:
        self.assertTrue(XDG_TERMINALS.is_file(), f"missing {XDG_TERMINALS}")
        entries = [
            line.strip()
            for line in XDG_TERMINALS.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.strip().startswith("#")
        ]
        self.assertEqual(entries, ["foot.desktop"])
        self.assertIn("TERMINAL=foot", ENV_CONF.read_text(encoding="utf-8"))
        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("etc/xdg/xdg-terminals.list", pkgbuild)

    def test_session_wires_xdg_user_dirs_and_xdg_autostart_without_duplicate_applets(self) -> None:
        target_text = SESSION_TARGET.read_text(encoding="utf-8")
        self.assertIn("Wants=xdg-user-dirs.service", target_text)
        self.assertIn("Wants=xdg-desktop-autostart.target", target_text)

        self.assertIn("enable xdg-user-dirs.service", USER_PRESET.read_text(encoding="utf-8"))
        self.assertIn("xdg-user-dirs.service", DESKTOP_INSTALL.read_text(encoding="utf-8"))
        self.assertIn("/usr/bin/xdg-user-dirs-update", SESSION_BIN.read_text(encoding="utf-8"))

        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        expected_overrides = (
            ("blueman.service", "kanso-bluetooth.service", "app-blueman@autostart.service"),
            ("nm-applet.service", "kanso-nm-applet.service", "app-nm\\\\x2dapplet@autostart.service"),
            ("xfce-polkit.service", "kanso-polkit.service", "app-xfce\\\\x2dpolkit@autostart.service"),
        )
        for src_name, kanso_unit, dest_name in expected_overrides:
            override_path = AUTOSTART_OVERRIDES / src_name
            self.assertTrue(override_path.is_file(), f"missing {override_path}")
            unit_text = override_path.read_text(encoding="utf-8")
            self.assertIn(f"ConditionPathExists=!/usr/lib/systemd/user/{kanso_unit}", unit_text)
            self.assertIn(src_name, pkgbuild)
            self.assertIn(dest_name, pkgbuild)

    def test_calamares_enables_fstrim_timer(self) -> None:
        text = CALAMARES_SERVICES.read_text(encoding="utf-8")
        self.assertIn("name: fstrim.timer", text)


if __name__ == "__main__":
    unittest.main()
