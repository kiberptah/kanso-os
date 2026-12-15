#!/usr/bin/env python3
"""Regression tests for the Kanso OS taskbar workspace switcher widget & docked schematic menu."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class WorkspaceSwitcherTests(unittest.TestCase):
    def test_sfwbar_pkgbuild_includes_and_applies_workspace_switcher_patch(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'workspace-switcher.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/workspace-switcher.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/workspace-switcher.patch").read_text(
            encoding="utf-8"
        )
        for expected in (
            "config/workspaces.widget",
            'export button "workspace_btn"',
            "action[LeftClick] = WorkspaceMenu()",
            "action[MiddleClick] = WorkspaceExpo()",
            "action[RightClick] = WorkspaceContextMenu()",
            'action[ScrollUp] = WorkspaceSwitch("prev")',
            'action[ScrollDown] = WorkspaceSwitch("next")',
            "src/gui/barworkspaces.c",
            "src/gui/barworkspaces.h",
            "wayfire_workspaces_get_snapshot",
            "wayfire_workspaces_switch_to",
            "wayfire_workspaces_step",
            "wf_ws_scroll_wrap_enabled",
            "# kanso_workspace_scroll_wrap =",
            "wayfire_workspaces_toggle_expo",
            "wayfire_workspaces_refresh_now",
            "wayfire_workspaces_get_name",
            "KansoWsMenu",
            "KansoWsCanvasItem",
            "bar_workspaces_attach_bar",
            "window.kanso-bar button#workspace_btn image {",
            "ws_half_icon_px",
            'if(!g_strcmp0(name, "workspace_btn") || !g_strcmp0(id, "workspace_btn"))',
        ):
            self.assertIn(expected, patch)

    def test_default_sfwbar_config_places_workspace_switcher_next_to_launcher(self) -> None:
        cfg = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        start_idx = cfg.find('style = "start_btn"')
        ws_idx = cfg.find('widget "workspaces.widget"')
        taskbar_idx = cfg.find("  taskbar {")
        self.assertNotEqual(start_idx, -1)
        self.assertNotEqual(ws_idx, -1)
        self.assertNotEqual(taskbar_idx, -1)
        self.assertLess(start_idx, ws_idx)
        self.assertLess(ws_idx, taskbar_idx)

        for selector in (
            "# kanso_workspace_scroll_wrap = false",
            "button#workspace_btn image {\n  min-width: 19px;\n  min-height: 37px;",
            "button#workspace_btn {",
            "  padding: 4px 2px;\n  margin: 1px 2px;",
            "button#workspace_btn:hover {",
            "button#workspace_btn.active {",
            "button#workspace_btn:active {",
            "menu.workspace-menu menuitem#workspace_canvas_item,",
            "box#workspace_menu_header {",
            "label#workspace_menu_title {",
            "label#workspace_menu_meta {",
        ):
            self.assertIn(selector, cfg)

    def test_kanso_settings_exposes_workspace_switcher_taskbar_module(self) -> None:
        core = (
            REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/taskbar.rs"
        ).read_text(encoding="utf-8")
        ui = (
            REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-ui/src/pages/taskbar.rs"
        ).read_text(encoding="utf-8")

        self.assertIn("pub show_workspace_switcher: bool,", core)
        self.assertIn("pub workspace_scroll_wrap: bool,", core)
        self.assertIn(r'widget \"workspaces.widget\"', core)
        self.assertIn('"Workspace Switcher"', ui)
        self.assertIn('"Wrap Workspace Scroll"', ui)
        self.assertIn("show_workspace_switcher", ui)
        self.assertIn("workspace_scroll_wrap", ui)

    def test_default_wayfire_ini_binds_expo_to_super_esc(self) -> None:
        import configparser

        wf = configparser.ConfigParser(interpolation=None, strict=False)
        wf.read(REPO_ROOT / "configs/skel/.config/wayfire.ini", encoding="utf-8")
        self.assertEqual(wf["expo"]["toggle"].strip(), "<super> KEY_ESC")


if __name__ == "__main__":
    unittest.main()
