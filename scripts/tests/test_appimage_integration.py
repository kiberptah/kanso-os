#!/usr/bin/env python3
"""Unit tests verifying Kanso OS native AppImage packaging, MIME, thumbnailer, and systemd wiring."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


class TestNativeAppImageIntegration(unittest.TestCase):
    def test_archiso_target_packages_include_appimage_runtime_and_handler(self) -> None:
        pkg_file = REPO_ROOT / "archiso" / "packages.x86_64"
        text = pkg_file.read_text(encoding="utf-8")
        target_pkgs: set[str] = set()
        in_live = False
        for raw in text.splitlines():
            line = raw.strip()
            if line == "# kanso:live-only-begin":
                in_live = True
                continue
            if line == "# kanso:live-only-end":
                in_live = False
                continue
            if not line or line.startswith("#") or in_live:
                continue
            target_pkgs.add(line.split("#", 1)[0].strip())

        for required in ("fuse2", "fuse3", "squashfs-tools", "kanso-appimage"):
            self.assertIn(required, target_pkgs, f"missing target package '{required}' in archiso/packages.x86_64")

    def test_mimeapps_and_desktop_handler_match_appimage_mimetypes(self) -> None:
        desktop = configparser.ConfigParser(interpolation=None)
        desktop.read(REPO_ROOT / "apps" / "kanso-appimage" / "kanso-appimage.desktop", encoding="utf-8")
        entry = desktop["Desktop Entry"]
        self.assertEqual(entry.get("Type"), "Application")
        self.assertEqual(entry.get("NoDisplay"), "true")
        self.assertIn("kanso-appimage open %f", entry.get("Exec", ""))
        self.assertEqual(entry.get("Icon"), "system-software-install")
        mimes = {m for m in entry.get("MimeType", "").split(";") if m}
        self.assertIn("application/vnd.appimage", mimes)
        self.assertIn("application/x-iso9660-appimage", mimes)

        mimeapps = configparser.ConfigParser(interpolation=None)
        mimeapps.read(REPO_ROOT / "configs" / "etc" / "xdg" / "mimeapps.list", encoding="utf-8")
        defaults = mimeapps["Default Applications"]
        self.assertEqual(defaults.get("application/vnd.appimage"), "kanso-appimage.desktop")
        self.assertEqual(defaults.get("application/x-iso9660-appimage"), "kanso-appimage.desktop")

    def test_thumbnailer_entry_is_valid(self) -> None:
        thumb = configparser.ConfigParser(interpolation=None)
        thumb.read(REPO_ROOT / "apps" / "kanso-appimage" / "kanso-appimage.thumbnailer", encoding="utf-8")
        entry = thumb["Thumbnailer Entry"]
        self.assertEqual(entry.get("TryExec"), "kanso-appimage")
        self.assertIn("%i", entry.get("Exec", ""))
        self.assertIn("%o", entry.get("Exec", ""))
        self.assertIn("%s", entry.get("Exec", ""))
        mimes = {m for m in entry.get("MimeType", "").split(";") if m}
        self.assertIn("application/vnd.appimage", mimes)
        self.assertIn("application/x-iso9660-appimage", mimes)

    def test_systemd_auto_prune_units_and_preset_wired(self) -> None:
        path_unit = configparser.ConfigParser(interpolation=None)
        path_unit.read(
            REPO_ROOT / "apps" / "kanso-appimage" / "systemd" / "kanso-appimage-prune.path",
            encoding="utf-8",
        )
        self.assertEqual(path_unit["Path"].get("PathChanged"), "%h/Applications")
        self.assertEqual(path_unit["Path"].get("Unit"), "kanso-appimage-prune.service")

        svc_unit = configparser.ConfigParser(interpolation=None)
        svc_unit.read(
            REPO_ROOT / "apps" / "kanso-appimage" / "systemd" / "kanso-appimage-prune.service",
            encoding="utf-8",
        )
        self.assertEqual(svc_unit["Service"].get("Type"), "oneshot")
        self.assertEqual(svc_unit["Service"].get("ExecStart"), "/usr/bin/kanso-appimage prune --quiet")

        preset_text = (REPO_ROOT / "configs" / "etc" / "systemd" / "user-preset" / "50-kanso.preset").read_text(
            encoding="utf-8"
        )
        self.assertIn("enable kanso-appimage-prune.path", preset_text)


if __name__ == "__main__":
    unittest.main()
