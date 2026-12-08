"""Regression tests for gap-free sfwbar window-preview -> context-menu handoff."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class PreviewMenuHandoffTests(unittest.TestCase):
    def test_patch_wired_in_pkgbuild(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'preview-menu-handoff.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/preview-menu-handoff.patch"', pkgbuild
        )

    def test_right_click_defers_preview_hide_until_menu_commits(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/preview-menu-handoff.patch"
        ).read_text(encoding="utf-8")
        # Both grouped (taskbarpopup) and ungrouped (taskbaritem) right-click paths
        # must prepare handoff instead of hiding previews synchronously before the
        # async VM action thread opens TaskbarMenu().
        self.assertIn("diff --git a/src/gui/taskbarpopup.c b/src/gui/taskbarpopup.c", patch)
        self.assertIn("diff --git a/src/gui/taskbaritem.c b/src/gui/taskbaritem.c", patch)
        self.assertIn("winpreview_prepare_menu_handoff();", patch)
        # Both menu_popup and barmenu_popup_internal bind the handoff around popup
        # creation so preview_win unmaps right after the menu's first painted frame.
        self.assertIn("winpreview_handoff_bind_menu(menu);", patch)
        self.assertIn("winpreview_handoff_menu_shown(menu);", patch)

    def test_handoff_commits_after_gdks_after_paint_and_flushes(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/preview-menu-handoff.patch"
        ).read_text(encoding="utf-8")
        # Must connect AFTER GdkFrameClock::after-paint so GDK's Wayland
        # on_frame_clock_after_paint calls wl_surface_commit on the menu first,
        # then hides preview_win and flushes both commits in one Wayland write.
        self.assertIn('g_signal_connect_after(G_OBJECT(handoff_clock),', patch)
        self.assertIn('"after-paint", G_CALLBACK(winpreview_handoff_after_paint_cb)', patch)
        self.assertIn('if(!handoff_pending || !handoff_popped_up || !handoff_drawn)', patch)
        self.assertIn("winpreview_hide_now();", patch)
        self.assertIn("winpreview_wl_flush();", patch)
        # Safety fallbacks: timeout + menu/toplevel abort signals + cancellation in hide_now.
        self.assertIn("WINPREVIEW_HANDOFF_TIMEOUT_MS", patch)
        self.assertIn("winpreview_handoff_abort_cb", patch)
        self.assertIn("winpreview_handoff_cancel();", patch)

    def test_right_mouse_button_press_suppresses_new_previews(self) -> None:
        patch = (
            REPO_ROOT / "packages/sfwbar/preview-menu-handoff.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("winpreview_right_button_press();", patch)
        self.assertIn("winpreview_right_button_release();", patch)
        self.assertIn("state & GDK_BUTTON3_MASK", patch)
        self.assertIn("button == BTN_RIGHT", patch)
        self.assertIn("!right_button_pressed", patch)

    def test_second_right_click_closes_open_context_menu(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'right-click-menu-toggle.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/right-click-menu-toggle.patch"', pkgbuild
        )
        patch = (
            REPO_ROOT / "packages/sfwbar/right-click-menu-toggle.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("bar_set_rmb_press_armed(TRUE);", patch)
        self.assertIn("if(!bar_is_rmb_press_armed())", patch)
        self.assertIn("bar_set_rmb_press_armed(FALSE);", patch)
        self.assertIn("preview_rmb_press_armed", patch)
        self.assertIn("bar_menu_bind_rmb_release_dismiss", patch)
        self.assertIn("bar_menu_rmb_outside_press_cb", patch)
        self.assertIn("bar_menu_rmb_outside_release_cb", patch)
        self.assertIn("gdk_window_get_width(ev->window)", patch)

    def test_single_main_window_focuses_and_multi_window_shows_new_window(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'taskbar-menu-single-window.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/taskbar-menu-single-window.patch"', pkgbuild
        )
        patch = (
            REPO_ROOT / "packages/sfwbar/taskbar-menu-single-window.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("app_info_is_single_main_window", patch)
        self.assertIn('"SingleMainWindow"', patch)
        self.assertIn('G_CALLBACK(taskbar_menu_focus_cb), focus_uid', patch)
        self.assertIn('(n_windows > 0) ? "New Window" : app_name', patch)


if __name__ == "__main__":
    unittest.main()
