#!/usr/bin/env python3
"""Regression tests for Kanso OS Qt/Kvantum Acrylic menu SVGs and opacity defaults."""

from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

REPO_ROOT = Path(__file__).resolve().parents[2]
MENU_SVG_IDS = {
    "menu-normal",
    "menu-normal-top",
    "menu-normal-bottom",
    "menu-normal-left",
    "menu-normal-right",
    "menu-normal-topleft",
    "menu-normal-topright",
    "menu-normal-bottomleft",
    "menu-normal-bottomright",
}


class KvantumAcrylicMenuTests(unittest.TestCase):
    def test_kvantum_svgs_define_rounded_acrylic_menu_with_top_bevel(self) -> None:
        cases = [
            ("KansoAcrylicDark", "#1c1c1c", "#ffffff", "0.16", "0.36"),
            ("KansoAcrylicLight", "#fafafa", "#000000", "0.18", "0.78"),
        ]
        for theme, body, outline_rgb, outline_a, bevel_a in cases:
            svg_path = REPO_ROOT / "configs/kvantum" / theme / f"{theme}.svg"
            self.assertTrue(svg_path.is_file(), f"Missing {svg_path}")
            text = svg_path.read_text(encoding="utf-8")
            root = ET.fromstring(text)
            ids = {e.attrib.get("id") for e in root.iter() if e.attrib.get("id") in MENU_SVG_IDS}
            self.assertEqual(ids, MENU_SVG_IDS)
            self.assertIn(f'fill="{body}"', text)
            self.assertIn(f'fill="{outline_rgb}" fill-opacity="{outline_a}"', text)
            self.assertIn(f'fill="#ffffff" fill-opacity="{bevel_a}"', text)

    def test_kvantum_kvconfigs_match_acrylic_opacity_and_10px_menu_frame(self) -> None:
        for theme, win_reduce, menu_reduce in (
            ("KansoAcrylicDark", 50, 50),
            ("KansoAcrylicLight", 18, 8),
        ):
            cfg = (REPO_ROOT / "configs/kvantum" / theme / f"{theme}.kvconfig").read_text(
                encoding="utf-8"
            )
            self.assertIn("translucent_windows=true", cfg)
            self.assertIn("blurring=false", cfg)
            self.assertIn("popup_blurring=false", cfg)
            self.assertIn(f"reduce_window_opacity={win_reduce}", cfg)
            self.assertIn(f"reduce_menu_opacity={menu_reduce}", cfg)
            self.assertIn("menu_shadow_depth=0", cfg)
            self.assertIn("[Menu]", cfg)
            self.assertIn("frame.top=10", cfg)
            self.assertIn("frame.element=menu", cfg)

    def test_kvantum_light_svg_tooltips_use_light_surface_not_pitch_black(self) -> None:
        svg_path = REPO_ROOT / "configs/kvantum/KansoAcrylicLight/KansoAcrylicLight.svg"
        root = ET.fromstring(svg_path.read_text(encoding="utf-8"))
        tooltip_ids = {
            "tooltip-normal",
            "tooltip-normal-left",
            "tooltip-normal-topleft",
            "tooltip-shadow-top",
            "tooltip-shadow-left",
            "tooltip-shadow-right",
            "tooltip-shadow-bottom",
            "tooltip-shadow-topleft",
            "tooltip-shadow-topright",
            "tooltip-shadow-bottomleft",
            "tooltip-shadow-bottomright",
        }
        found: set[str] = set()
        for elem in root.iter():
            eid = elem.attrib.get("id")
            if eid in tooltip_ids:
                found.add(eid)
                xml_snippet = ET.tostring(elem, encoding="unicode")
                self.assertIn("#fafafa", xml_snippet, f"{eid} must use Light #fafafa fill")
                self.assertNotIn("#0a0a0a", xml_snippet, f"{eid} must not use Dark #0a0a0a fill")
        self.assertEqual(found, tooltip_ids)

    def test_desktop_config_pkgbuild_installs_custom_kvantum_svgs(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/kanso-desktop-config/PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertIn("KansoAcrylicDark/KansoAcrylicDark.svg", pkgbuild)
        self.assertIn("KansoAcrylicLight/KansoAcrylicLight.svg", pkgbuild)
        self.assertNotIn("KvGnomeDark.svg", pkgbuild)
        self.assertNotIn("KvGnome.svg", pkgbuild)


if __name__ == "__main__":
    unittest.main()
