#!/usr/bin/env python3
"""Regression tests for Kanso OS window header right-click context menu & comfort size."""

from __future__ import annotations

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class WindowHeaderMenuTests(unittest.TestCase):
    def test_wayfire_patch_exposes_window_menu_event_and_comfort_size_ipc(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/wayfire/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'window-menu-ipc-and-comfort-size.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/window-menu-ipc-and-comfort-size.patch"', pkgbuild
        )

        patch = (
            REPO_ROOT / "packages/wayfire/window-menu-ipc-and-comfort-size.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "compute_comfort_geometry",
            "wm-actions/set-maximized",
            "wm-actions/set-comfort-size",
            "view-show-window-menu",
            "can-resize",
        ):
            self.assertIn(symbol, patch)

    def test_pixdecor_patch_targets_owning_view_header_and_sets_relative_position(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/pixdecor/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'titlebar-right-click-menu.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/titlebar-right-click-menu.patch"', pkgbuild
        )

        patch = (
            REPO_ROOT / "packages/pixdecor/titlebar-right-click-menu.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "DECORATION_ACTION_SHOW_WINDOW_MENU",
            "right_click_grabbed",
            "DECORATION_AREA_TITLE",
            "DECORATION_AREA_BUTTON",
            "data.relative_position",
            "data.view = view;",
        ):
            self.assertIn(symbol, patch)

    def test_wayfire_ini_excludes_window_menu_backdrop_from_blur_and_fade(self) -> None:
        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        blur_line = next(
            (l for l in wf.splitlines() if l.strip().startswith("blur_by_default")), ""
        )
        ignore_line = next(
            (l for l in wf.splitlines() if l.strip().startswith("ignore_views")), ""
        )
        fade_line = next(
            (l for l in wf.splitlines() if l.strip().startswith("fade_enabled_for")), ""
        )
        self.assertIn('!(app_id is "kanso-window-menu-backdrop")', blur_line)
        self.assertIn('app_id is "kanso-window-menu"', ignore_line)
        self.assertIn('app_id is "kanso-window-menu-backdrop"', ignore_line)
        self.assertIn('!(app_id is "kanso-window-menu-backdrop")', fade_line)

    def test_kanso_window_menu_package_and_service_are_wired(self) -> None:
        self.assertTrue((REPO_ROOT / "apps/kanso-window-menu/SPEC.md").is_file())
        self.assertTrue((REPO_ROOT / "packages/kanso-window-menu/PKGBUILD").is_file())
        self.assertTrue(
            (REPO_ROOT / "configs/etc/systemd/user/kanso-window-menu.service").is_file()
        )
        archiso_pkgs = (REPO_ROOT / "archiso/packages.x86_64").read_text(encoding="utf-8")
        self.assertIn("\nkanso-window-menu\n", archiso_pkgs)

    def test_daemon_avoids_reentrant_refcell_borrow_during_gtk_show(self) -> None:
        win_rs = (
            REPO_ROOT / "apps/kanso-window-menu/crates/kanso-window-menu-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("fn prepare_show(", win_rs)
        self.assertIn("fn prepare_hide(", win_rs)
        self.assertIn("state_rc.try_borrow()", win_rs)
        self.assertIn("frame.show_all();", win_rs)

    def test_kanso_header_windows_use_canonical_extruded_surface_primitive(self) -> None:
        win_rs = (
            REPO_ROOT / "apps/kanso-window-menu/crates/kanso-window-menu-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        style_rs = (
            REPO_ROOT / "apps/kanso-window-menu/crates/kanso-window-menu-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("kanso-extruded-shell", win_rs)
        self.assertIn("kanso-extruded", win_rs)
        self.assertIn("host-window", win_rs)
        self.assertIn("seam-top", win_rs)
        self.assertIn("flush-left", win_rs)
        self.assertIn("flush-right", win_rs)
        self.assertIn("compute_resolved_menu_placement", win_rs)
        self.assertIn("LiveStyle::install", style_rs)
        foundation = (REPO_ROOT / "apps/kanso-ui/src/foundation.rs").read_text(encoding="utf-8")
        self.assertIn('layer("extruded.css", FALLBACK_EXTRUDED)', foundation)
        self.assertIn("&self.extruded,", foundation)

    def test_wayfire_acrylic_patch_shares_pre_window_blur_with_extruded_window_menu(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        for symbol in (
            "is_window_header_menu_layer_namespace",
            "get_window_menu_host_view",
            "get_kanso_header_global_box",
            "kanso-window-menu",
            "on_show_window_menu",
            "flush_below_header",
        ):
            self.assertIn(symbol, patch)


if __name__ == "__main__":
    unittest.main()
