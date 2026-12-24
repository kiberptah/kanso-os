"""Regression tests for sfwbar taskbar icon order stability across workspace switches."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class TaskbarWorkspaceOrderTests(unittest.TestCase):
    def test_patch_wired_in_pkgbuild(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'taskbar-workspace-order.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/taskbar-workspace-order.patch"', pkgbuild
        )

    def test_workspace_taskbar_patches(self) -> None:
        for package in ("wayfire", "sfwbar"):
            root = REPO_ROOT / "packages" / package
            pkgbuild = (root / "PKGBUILD").read_text(encoding="utf-8")
            self.assertIn("'workspace-taskbar.patch'", pkgbuild)
            self.assertIn('patch -Np1 -i "${srcdir}/workspace-taskbar.patch"', pkgbuild)

        stream = (REPO_ROOT / "packages/wayfire/workspace-taskbar.patch").read_text()
        self.assertIn('if (is_de && (view->get_app_id() == "sfwbar"))', stream)
        self.assertLess(stream.index("continue;"), stream.index("instances.size()"))

        bar = (REPO_ROOT / "packages/sfwbar/workspace-taskbar.patch").read_text()
        self.assertLess(bar.index("if(!syncing)"), bar.index("wf_ws_ensure_grid(wset)"))
        self.assertLess(bar.index("wf_ws_ensure_grid(wset)"), bar.index("need_views_refresh = TRUE"))

    def test_expo_uses_matching_noninteractive_workspace_bars(self) -> None:
        patches = {}
        for package in ("wayfire", "sfwbar"):
            root = REPO_ROOT / "packages" / package
            build = (root / "PKGBUILD").read_text()
            self.assertIn("'expo-taskbars.patch'", build)
            self.assertLess(build.index('srcdir}/workspace-taskbar.patch'),
                            build.index('srcdir}/expo-taskbars.patch'))
            patches[package] = (root / "expo-taskbars.patch").read_text()

        stream, bar = patches["wayfire"], patches["sfwbar"]
        self.assertIn('app_id.rfind("sfwbar-expo:", 0) != 0', stream)
        self.assertIn('view->get_app_id() == panel', stream)
        self.assertIn('ch->is_enabled() || preview', stream)
        self.assertIn('"sfwbar-expo:%d:%d", x, y', bar)
        self.assertIn('WF_WS_ID(wset->index, x, y), x, y, y * wset->w + x + 1', bar)
        self.assertIn('active = bar_expo_workspace(widget)', bar)
        self.assertIn('gtk_layer_set_exclusive_zone(GTK_WINDOW(self), -1)', bar)
        self.assertIn('wf_ws_expo(output, json_bool_by_name(json, "state", FALSE))', bar)
        self.assertIn('g_clear_pointer(&o->previews, g_ptr_array_unref)', bar)

    def test_wintree_workspace_updates_preserve_non_pager_order(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/taskbar-workspace-order.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("window_workspace", patch)
        self.assertIn("taskbar_shell_item_workspace", patch)
        self.assertIn("if(priv->api_id == API_PAGER)", patch)
        self.assertIn("taskbar_shell_item_invalidate(win, self);", patch)

    def test_wayfire_workspaces_debounces_geometry_burst_and_syncs_wsets(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/taskbar-workspace-order.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("wf_ws_schedule_geom_sync", patch)
        self.assertIn("wf_ws_cancel_geom_sync", patch)
        self.assertIn('wf_ws_oneshot_call("window-rules/list-wsets", NULL)', patch)


if __name__ == "__main__":
    unittest.main()
