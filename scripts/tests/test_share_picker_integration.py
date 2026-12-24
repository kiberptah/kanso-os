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

            hooks = cfg["screencast"]
            self.assertEqual(hooks["exec_before"], 'kanso-notifications inhibit --id screen-share --reason "Screen sharing"')
            self.assertEqual(hooks["exec_after"], "kanso-notifications uninhibit --id screen-share")

    def test_portal_exit_releases_only_screen_share_references(self) -> None:
        dropin = "systemd/user/xdg-desktop-portal-wlr.service.d/kanso-notifications.conf"
        cfg = configparser.ConfigParser(interpolation=None)
        cfg.read(REPO_ROOT / "configs/etc" / dropin, encoding="utf-8")
        self.assertEqual(
            cfg["Service"]["ExecStopPost"],
            "-/usr/bin/kanso-notifications uninhibit --id screen-share --all",
        )
        recipe = (REPO_ROOT / "packages/kanso-desktop-config/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn(f"usr/lib/{dropin}", recipe)

    def test_kanso_desktop_config_installs_system_portal_chooser_and_depends_on_picker(self) -> None:
        pkgbuild = (REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'kanso-share-picker'", pkgbuild)
        self.assertIn("etc/xdg/xdg-desktop-portal-wlr/config", pkgbuild)

    def test_build_repo_stages_kanso_share_picker_before_desktop_config(self) -> None:
        script = (REPO_ROOT / "scripts" / "build-repo.sh").read_text(encoding="utf-8")
        self.assertIn("kanso-share-picker-src.tar.gz", script)
        self.assertIn("kanso-share-picker", script)

    def test_desktop_entry_and_layer_shell_wayfire_rules_configured(self) -> None:
        desktop = configparser.ConfigParser(interpolation=None)
        desktop.read(REPO_ROOT / "apps" / "kanso-share-picker" / "kanso-share-picker.desktop", encoding="utf-8")
        entry = desktop["Desktop Entry"]
        self.assertEqual(entry.get("Type"), "Application")
        self.assertEqual(entry.get("NoDisplay"), "true")
        self.assertEqual(entry.get("Icon"), "video-display-symbolic")
        self.assertEqual(entry.get("StartupWMClass"), "kanso-share-picker")

        pkgbuild = (REPO_ROOT / "packages" / "kanso-share-picker" / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'gtk-layer-shell'", pkgbuild)
        self.assertIn("kanso-share-picker.desktop", pkgbuild)

        wf = (REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini").read_text(encoding="utf-8")
        self.assertIn('!(app_id is "kanso-share-picker-backdrop")', wf)
        self.assertIn('app_id is "kanso-share-picker"', wf)

        style_rs = (
            REPO_ROOT / "apps" / "kanso-share-picker" / "crates" / "kanso-share-picker-ui" / "src" / "style.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("background-color: @kanso_bg_popover;", style_rs)
        self.assertIn("border: 1px solid @kanso_shell_outline;", style_rs)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", style_rs)


if __name__ == "__main__":
    unittest.main()
