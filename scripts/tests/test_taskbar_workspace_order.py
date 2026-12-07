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
