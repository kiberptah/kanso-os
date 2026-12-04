#!/usr/bin/env python3
"""Regression tests for Kanso OS Acrylic context menus and popup glass parity."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class AcrylicContextMenuTests(unittest.TestCase):
    def test_wayfire_blurs_unmanaged_popups_and_sfwbar_overlays(self) -> None:
        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        blur_line = next(
            (line for line in wf.splitlines() if line.strip().startswith("blur_by_default")),
            "",
        )
        self.assertIn('type is "toplevel"', blur_line)
        self.assertIn('type is "unmanaged"', blur_line)
        self.assertIn('app_id is "kanso-launcher"', blur_line)
        self.assertIn('app_id is "sfwbar-preview"', blur_line)
        self.assertIn('app_id is "sfwbar-tooltip"', blur_line)

    def test_wayfire_acrylic_patch_clips_xdg_popups(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        self.assertIn("wayfire/nonstd/wlroots-full.hpp", patch)
        self.assertIn("wlr_xdg_popup_try_from_wlr_surface", patch)
        self.assertIn("xdg->geometry.width", patch)
        self.assertIn("set_clip_region(clip_rect, 0.0f, data.target.scale)", patch)

    def test_tokens_sync_popover_alpha_and_window_outline(self) -> None:
        dark = (REPO_ROOT / "configs/skel/.config/kanso/tokens-dark.css").read_text(encoding="utf-8")
        light = (REPO_ROOT / "configs/skel/.config/kanso/tokens-light.css").read_text(encoding="utf-8")
        self.assertIn("@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);", dark)
        self.assertIn("@define-color kanso_outline      rgba(255, 255, 255, 0.16);", dark)
        self.assertIn("@define-color kanso_bg_popover   rgba(250, 250, 250, 0.50);", light)
        self.assertIn("@define-color kanso_outline      rgba(0, 0, 0, 0.18);", light)

    def test_gtk_and_sfwbar_menus_have_acrylic_outline_and_top_bevel(self) -> None:
        gtk3 = (REPO_ROOT / "configs/skel/.config/gtk-3.0/gtk.css").read_text(encoding="utf-8")
        gtk4 = (REPO_ROOT / "configs/skel/.config/gtk-4.0/gtk.css").read_text(encoding="utf-8")
        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(encoding="utf-8")

        for css in (gtk3, gtk4, sfwbar):
            self.assertIn("border: 1px solid @kanso_outline;", css)
            self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", css)

    def test_kanso_launcher_uses_native_gtk_menu_xdg_popup_with_acrylic_chrome(self) -> None:
        win_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        style_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/style.rs"
        ).read_text(encoding="utf-8")

        self.assertIn("popup_at_widget", win_rs)
        self.assertIn("popup_at_rect", win_rs)
        self.assertIn("popup_menu_open", win_rs)
        self.assertIn("menu.kanso-context-menu", style_rs)
        self.assertIn("background-color: @kanso_bg_popover;", style_rs)
        self.assertIn("border: 1px solid @kanso_outline;", style_rs)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", style_rs)


if __name__ == "__main__":
    unittest.main()
