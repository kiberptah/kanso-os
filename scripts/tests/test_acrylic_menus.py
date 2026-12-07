#!/usr/bin/env python3
"""Regression tests for Kanso OS Acrylic context menus and popup glass parity."""

from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class AcrylicContextMenuTests(unittest.TestCase):
    def test_wayfire_blurs_unmanaged_popups_and_shell_panels_and_overlays(self) -> None:
        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        blur_line = next(
            (line for line in wf.splitlines() if line.strip().startswith("blur_by_default")),
            "",
        )
        self.assertIn('type is "toplevel"', blur_line)
        self.assertIn('type is "unmanaged"', blur_line)
        self.assertIn('type is "panel"', blur_line)
        self.assertIn('type is "overlay"', blur_line)
        self.assertIn('!(app_id is "kanso-launcher-backdrop")', blur_line)
        self.assertIn('!(app_id is "kanso-switcher-backdrop")', blur_line)
        self.assertIn('!(app_id is "selection")', blur_line)

    def test_wayfire_acrylic_patch_clips_xdg_popups(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        self.assertIn("wayfire/nonstd/wlroots-full.hpp", patch)
        self.assertIn("wlr_xdg_popup_try_from_wlr_surface", patch)
        self.assertIn("xdg->geometry.width", patch)
        self.assertIn("set_clip_region(clip_rect, 0.0f, data.target.scale)", patch)

    def test_tokens_sync_bar_and_popover_alpha_and_window_outline(self) -> None:
        dark = (REPO_ROOT / "configs/skel/.config/kanso/tokens-dark.css").read_text(encoding="utf-8")
        light = (REPO_ROOT / "configs/skel/.config/kanso/tokens-light.css").read_text(encoding="utf-8")
        self.assertIn("@define-color kanso_bg           rgba(22, 22, 22, 0.50);", dark)
        self.assertIn("@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);", dark)
        self.assertIn("@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);", dark)
        self.assertIn("@define-color kanso_outline      rgba(255, 255, 255, 0.16);", dark)
        self.assertIn("@define-color kanso_bg           rgba(246, 246, 246, 0.50);", light)
        self.assertIn("@define-color kanso_bg_bar       rgba(246, 246, 246, 0.50);", light)
        self.assertIn("@define-color kanso_bg_popover   rgba(250, 250, 250, 0.50);", light)
        self.assertIn("@define-color kanso_outline      rgba(0, 0, 0, 0.18);", light)

    def test_gtk_sfwbar_and_shell_overlays_have_acrylic_outline_and_top_bevel(self) -> None:
        gtk3 = (REPO_ROOT / "configs/skel/.config/gtk-3.0/gtk.css").read_text(encoding="utf-8")
        gtk4 = (REPO_ROOT / "configs/skel/.config/gtk-4.0/gtk.css").read_text(encoding="utf-8")
        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(encoding="utf-8")
        swaync = (REPO_ROOT / "configs/skel/.config/swaync/style.css").read_text(encoding="utf-8")
        switcher = (
            REPO_ROOT / "apps/kanso-switcher/crates/kanso-switcher-ui/src/style.rs"
        ).read_text(encoding="utf-8")

        for css in (gtk3, gtk4, sfwbar, swaync, switcher):
            self.assertIn("border: 1px solid @kanso_outline;", css)
            self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", css)

        # Taskbar bar window itself keeps plain material without a top bevel
        win_block = sfwbar.split("window {", 1)[1].split("}", 1)[0]
        self.assertIn("background-color: @kanso_bg_bar;", win_block)
        self.assertNotIn("kanso_top_bevel", win_block)

        # Taskbar calendar popup uses Acrylic glass + outline + top bevel
        cal_block = sfwbar.split("grid#cal_popup_grid {", 1)[1].split("}", 1)[0]
        self.assertIn("background-color: @kanso_bg_popover;", cal_block)
        self.assertIn("border: 1px solid @kanso_outline;", cal_block)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", cal_block)

        # SwayNC control center and notifications both have Acrylic outline + top bevel
        self.assertGreaterEqual(swaync.count("box-shadow: inset 0 2px 0 @kanso_top_bevel;"), 2)

        # Both horizontal and vertical switcher frames have Acrylic outline + top bevel
        self.assertGreaterEqual(switcher.count("box-shadow: inset 0 2px 0 @kanso_top_bevel;"), 2)

    def test_sfwbar_sets_explicit_layer_shell_namespace(self) -> None:
        patch = (REPO_ROOT / "packages/sfwbar/bar-namespace.patch").read_text(encoding="utf-8")
        self.assertIn('gtk_layer_set_namespace(GTK_WINDOW(self), "sfwbar");', patch)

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
        self.assertIn("border-color: @kanso_outline;", style_rs)
        self.assertIn("background-color: @kanso_bg_popover;", style_rs)
        self.assertIn("border: 1px solid @kanso_outline;", style_rs)
        self.assertGreaterEqual(style_rs.count("box-shadow: inset 0 2px 0 @kanso_top_bevel;"), 2)

    def test_kanso_launcher_dynamic_bevel_side_syncs_with_taskbar_edge(self) -> None:
        taskbar_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-core/src/taskbar.rs"
        ).read_text(encoding="utf-8")
        win_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        style_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/style.rs"
        ).read_text(encoding="utf-8")

        self.assertIn("pub enum BevelSide", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Top", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Bottom", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Right", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Left", taskbar_rs)
        self.assertIn("kanso-launcher-bevel-overlay", win_rs)
        self.assertIn("kanso-launcher-bevel-overlay", style_rs)
        self.assertIn("bevel_side.inset_offset_px()", style_rs)
        self.assertIn("box-shadow: inset {bevel_x}px {bevel_y}px 0 @kanso_top_bevel;", style_rs)
        self.assertIn("new_anchor.bevel_side != self.anchor.bevel_side", win_rs)

    def test_wayfire_blur_patch_has_opaque_region_fast_path(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        self.assertIn("compute_blur_opaque_info", patch)
        self.assertIn("map_blur_node_to_root", patch)
        self.assertIn("strict_opaque", patch)
        self.assertIn("needs_blur", patch)
        self.assertIn("compute_visibility(wf::output_t *output, wf::regionf_t& visible)", patch)
        self.assertIn("workarounds/enable_opaque_region_damage_optimizations", patch)

    def test_nvidia_gpu_detect_avoids_firefox_vulkan_video_stalls(self) -> None:
        script = (REPO_ROOT / "calamares/jobs/gpu-detect.sh").read_text(encoding="utf-8")
        self.assertIn("/etc/environment.d/60-kanso-nvidia.conf", script)
        self.assertIn("NVD_BACKEND=direct", script)
        self.assertIn('pref("media.hardware-video-decoding.enabled", false);', script)
        self.assertNotIn("media.hardware-video-decoding-vulkan.force-enabled", script)


if __name__ == "__main__":
    unittest.main()
