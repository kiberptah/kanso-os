#!/usr/bin/env python3
"""Unit tests verifying Kanso OS native Flatpak/Flathub packaging, MIME/URI, and thumbnailer wiring."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

EXPECTED_FLATPAK_HANDLERS = (
    "application/vnd.flatpak.ref",
    "application/vnd.flatpak",
    "application/vnd.flatpak.repo",
    "x-scheme-handler/flatpak+https",
    "x-scheme-handler/appstream",
)


class TestNativeFlatpakIntegration(unittest.TestCase):
    def test_archiso_target_packages_include_flatpak_runtime_and_handler(self) -> None:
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

        for required in ("flatpak", "kanso-flatpak"):
            self.assertIn(required, target_pkgs, f"missing target package '{required}' in archiso/packages.x86_64")

    def test_mimeapps_and_desktop_handler_match_flatpak_mimetypes_and_schemes(self) -> None:
        desktop = configparser.ConfigParser(interpolation=None)
        desktop.read(REPO_ROOT / "apps" / "kanso-flatpak" / "kanso-flatpak.desktop", encoding="utf-8")
        entry = desktop["Desktop Entry"]
        self.assertEqual(entry.get("Type"), "Application")
        self.assertEqual(entry.get("NoDisplay"), "true")
        self.assertIn("kanso-flatpak open %u", entry.get("Exec", ""))
        self.assertEqual(entry.get("Icon"), "system-software-install")
        mimes = {m for m in entry.get("MimeType", "").split(";") if m}
        for mime in EXPECTED_FLATPAK_HANDLERS:
            self.assertIn(mime, mimes)

        mimeapps = configparser.ConfigParser(interpolation=None)
        mimeapps.read(REPO_ROOT / "configs" / "etc" / "xdg" / "mimeapps.list", encoding="utf-8")
        defaults = mimeapps["Default Applications"]
        for mime in EXPECTED_FLATPAK_HANDLERS:
            self.assertEqual(defaults.get(mime), "kanso-flatpak.desktop")

    def test_thumbnailer_entry_is_valid(self) -> None:
        thumb = configparser.ConfigParser(interpolation=None)
        thumb.read(REPO_ROOT / "apps" / "kanso-flatpak" / "kanso-flatpak.thumbnailer", encoding="utf-8")
        entry = thumb["Thumbnailer Entry"]
        self.assertEqual(entry.get("TryExec"), "kanso-flatpak")
        self.assertIn("%i", entry.get("Exec", ""))
        self.assertIn("%o", entry.get("Exec", ""))
        self.assertIn("%s", entry.get("Exec", ""))
        mimes = {m for m in entry.get("MimeType", "").split(";") if m}
        self.assertIn("application/vnd.flatpak", mimes)


if __name__ == "__main__":
    unittest.main()
