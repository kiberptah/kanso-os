#!/usr/bin/env python3
"""Headless unit tests for configs/bin/kanso-theme-toggle (Stage 2 exit gate)."""

from __future__ import annotations

import configparser
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SKEL_DIR = REPO_ROOT / "configs" / "skel"
THEME_CLI = REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle"


class TestKansoThemeToggle(unittest.TestCase):
    def _make_fake_home(self, tmp: str) -> Path:
        home = Path(tmp) / "home"
        shutil.copytree(SKEL_DIR, home)
        return home

    def test_dry_run_makes_zero_mutations(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            before_state = (home / ".config" / "kanso" / "theme-state").read_text(encoding="utf-8")
            before_wf = (home / ".config" / "wayfire.ini").read_text(encoding="utf-8")

            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--dry-run", "--home", str(home)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("[DRY-RUN]", proc.stdout)
            self.assertIn("dark -> light (dry-run)", proc.stdout)
            self.assertEqual((home / ".config" / "kanso" / "theme-state").read_text(encoding="utf-8"), before_state)
            self.assertEqual((home / ".config" / "wayfire.ini").read_text(encoding="utf-8"), before_wf)

    def test_atomic_dark_light_dark_roundtrip(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"

            # Toggle dark -> light
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "light")
            self.assertIn("tokens-light.css", (cfg / "kanso" / "tokens.css").read_text(encoding="utf-8"))
            self.assertIn("gtk-theme-name=adw-gtk3\n", (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn("gtk-icon-theme-name=Kanso-Colibre-Light", (cfg / "gtk-4.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn("theme=KansoAcrylicLight", (cfg / "Kvantum" / "kvantum.kvconfig").read_text(encoding="utf-8"))
            self.assertIn("icon_theme=Kanso-Colibre-Light", (cfg / "qt6ct" / "qt6ct.conf").read_text(encoding="utf-8"))
            self.assertIn("theme-light.ini", (cfg / "foot" / "theme.ini").read_text(encoding="utf-8"))
            self.assertIn("kanso-light.png", (cfg / "hypr" / "hyprlock.conf").read_text(encoding="utf-8"))

            # Verify wayfire.ini remains valid INI and preserves keybindings
            wf_text = (cfg / "wayfire.ini").read_text(encoding="utf-8")
            parser = configparser.ConfigParser(interpolation=None, strict=False)
            parser.read_string(wf_text)
            self.assertEqual(parser["blur"]["tint_color"], "0.957 0.965 0.980 1.0")
            self.assertEqual(parser["pixdecor"]["button_layout"], ":minimize,maximize,close")
            self.assertEqual(
                parser["animate"]["fade_enabled_for"],
                'type equals "overlay" & !(app_id is "sfwbar-preview") & !(app_id is "kanso-launcher-backdrop") & !(app_id is "kanso-switcher") & !(app_id is "kanso-switcher-backdrop")',
            )
            self.assertEqual(parser["command"]["binding_launcher"], "<super>")
            self.assertEqual(parser["command"]["command_launcher"], "kanso-launcher toggle")
            self.assertEqual(parser["command"]["binding_switcher_next"], "<alt> KEY_TAB")
            self.assertEqual(parser["command"]["command_switcher_next"], "kanso-switcher next")
            self.assertEqual(parser["command"]["binding_switcher_prev"], "<alt> <shift> KEY_TAB")
            self.assertEqual(parser["command"]["command_switcher_prev"], "kanso-switcher prev")
            self.assertEqual(parser["command"]["binding_screenshot_full"], "KEY_SYSRQ | KEY_PRINT")
            self.assertNotIn("release_binding_launcher", parser["command"])
            self.assertEqual(parser["command"]["command_files"], "thunar")

            # Toggle back light -> dark (implicit toggle)
            proc2 = subprocess.run(
                [sys.executable, str(THEME_CLI), "--home", str(home)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc2.returncode, 0, proc2.stderr)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "dark")
            self.assertIn("tokens-dark.css", (cfg / "kanso" / "tokens.css").read_text(encoding="utf-8"))
            self.assertIn("theme=KansoAcrylicDark", (cfg / "Kvantum" / "kvantum.kvconfig").read_text(encoding="utf-8"))

    def test_gtk3_thunar_translucent_and_accent_highlight_rules(self) -> None:
        gtk3_css = (SKEL_DIR / ".config" / "gtk-3.0" / "gtk.css").read_text(encoding="utf-8")
        # Inner Thunar views & chrome must be transparent so Acrylic glass shows through
        for selector in (
            ".thunar .standard-view .view",
            ".thunar .sidebar .view",
            ".thunar .shortcuts-pane .view",
            ".thunar .location-bar",
            ".thunar .standard-view treeview.view header button",
            ".thunar notebook > stack",
            ".thunar scrollbar",
        ):
            self.assertIn(selector, gtk3_css)

        # Hover & selection highlighters must follow @kanso_accent / @kanso_accent_fg
        self.assertIn(".thunar .standard-view treeview.view:not(:selected):hover", gtk3_css)
        self.assertIn("alpha(@kanso_accent,", gtk3_css)
        self.assertIn(".thunar .standard-view .view:selected", gtk3_css)
        self.assertIn("background-image: image(@kanso_accent);", gtk3_css)
        self.assertIn("color: @kanso_accent_fg;", gtk3_css)

    def test_colibre_icon_themes_and_aliases_valid(self) -> None:
        import xml.etree.ElementTree as ET

        icons_root = REPO_ROOT / "configs" / "icons"
        for mode, inherits in (("Dark", "Papirus-Dark,hicolor"), ("Light", "Papirus-Light,hicolor")):
            theme_dir = icons_root / f"Kanso-Colibre-{mode}"
            index_file = theme_dir / "index.theme"
            self.assertTrue(index_file.is_file(), f"Missing {index_file}")
            parser = configparser.ConfigParser(interpolation=None, strict=False)
            parser.read_string(index_file.read_text(encoding="utf-8"))
            self.assertEqual(parser["Icon Theme"]["Name"], f"Kanso-Colibre-{mode}")
            self.assertEqual(parser["Icon Theme"]["Inherits"], inherits)

            svgs = list((theme_dir / "scalable").rglob("*.svg"))
            self.assertGreaterEqual(len(svgs), 70)
            for svg in svgs:
                ET.fromstring(svg.read_text(encoding="utf-8"))

        aliases_file = icons_root / "aliases.tsv"
        self.assertTrue(aliases_file.is_file())
        alias_count = 0
        for line in aliases_file.read_text(encoding="utf-8").splitlines():
            if not line.strip() or line.startswith("#"):
                continue
            cat, alias, target = line.split("\t")
            self.assertTrue(alias)
            for mode in ("Dark", "Light"):
                target_svg = icons_root / f"Kanso-Colibre-{mode}" / "scalable" / cat / f"{target}.svg"
                self.assertTrue(target_svg.is_file(), f"Broken alias target: {target_svg}")
            alias_count += 1
        self.assertGreaterEqual(alias_count, 300)

        thunar_xml = SKEL_DIR / ".config" / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml"
        self.assertIn('name="misc-symbolic-icons-in-toolbar" type="bool" value="false"', thunar_xml.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
