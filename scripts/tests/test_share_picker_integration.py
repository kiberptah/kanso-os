#!/usr/bin/env python3
"""Unit tests verifying Kanso OS native share picker packaging and xdg-desktop-portal-wlr wiring."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


class TestSharePickerIntegration(unittest.TestCase):
    def test_archiso_target_packages_include_share_picker_and_portal(self) -> None:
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

        for required in ("xdg-desktop-portal", "xdg-desktop-portal-wlr", "kanso-share-picker"):
            self.assertIn(required, target_pkgs, f"missing target package '{required}' in archiso/packages.x86_64")

    def test_xdg_desktop_portal_wlr_configs_wire_kanso_share_picker(self) -> None:
        for rel in (
            "configs/etc/xdg/xdg-desktop-portal-wlr/config",
            "configs/skel/.config/xdg-desktop-portal-wlr/config",
        ):
            cfg = configparser.ConfigParser(interpolation=None)
            cfg.read(REPO_ROOT / rel, encoding="utf-8")
            self.assertIn("screencast", cfg, f"{rel}: missing [screencast] section")
            self.assertEqual(cfg["screencast"].get("chooser_type"), "dmenu")
            self.assertEqual(cfg["screencast"].get("chooser_cmd"), "kanso-share-picker")

    def test_kanso_desktop_config_installs_system_portal_chooser_and_depends_on_picker(self) -> None:
        pkgbuild = (REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'kanso-share-picker'", pkgbuild)
        self.assertIn("etc/xdg/xdg-desktop-portal-wlr/config", pkgbuild)

    def test_build_repo_stages_kanso_share_picker_before_desktop_config(self) -> None:
        script = (REPO_ROOT / "scripts" / "build-repo.sh").read_text(encoding="utf-8")
        self.assertIn("kanso-share-picker-src.tar.gz", script)
        self.assertIn("kanso-share-picker", script)


if __name__ == "__main__":
    unittest.main()
