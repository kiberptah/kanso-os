"""Regression tests for sfwbar tray icon drag-and-drop reordering."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class TrayDndTests(unittest.TestCase):
    def test_sfwbar_config_disables_tray_sort_for_drag_reorder(self) -> None:
        cfg = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        tray_block = cfg.split("  tray {", 1)[1].split("  }", 1)[0]
        self.assertIn("sort = false", tray_block)

    def test_tray_dnd_patch_wired_and_excludes_clock_notifications_showdesktop(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'tray-dnd.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/tray-dnd.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/tray-dnd.patch").read_text(encoding="utf-8")
        self.assertIn("tray-order.conf", patch)
        self.assertIn('g_strcmp0(name, "clock")', patch)
        self.assertIn('g_strcmp0(name, "showdesktop")', patch)
        self.assertIn("bar_is_notifications_btn(inner)", patch)
        self.assertIn('g_strdup("widget:audio")', patch)
        self.assertIn('g_strdup("widget:language")', patch)
        self.assertIn("bar_adopt_tray_widgets", patch)

    def test_bluetooth_left_click_opens_tray_menu(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'bluetooth-left-click-menu.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/bluetooth-left-click-menu.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/bluetooth-left-click-menu.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("tray_item_is_bluetooth", patch)
        self.assertIn('"blueman"', patch)
        self.assertIn('"/org/blueman/"', patch)


if __name__ == "__main__":
    unittest.main()
