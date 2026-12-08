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
        self.assertIn('!(app_id is "kanso-volume-backdrop")', blur_line)
        self.assertIn('!(app_id is "kanso-window-menu-backdrop")', blur_line)
        self.assertIn('!(app_id is "kanso-notifications-backdrop")', blur_line)
        self.assertIn('!(app_id is "selection")', blur_line)

    def test_wayfire_acrylic_patch_clips_xdg_popups(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        self.assertIn("wayfire/nonstd/wlroots-full.hpp", patch)
        self.assertIn("wlr_xdg_popup_try_from_wlr_surface", patch)
        self.assertIn("xdg->geometry.width", patch)
        self.assertIn("set_clip_region(clip_rect, 0.0f, data.target.scale)", patch)

    def test_wayfire_acrylic_patch_shares_pre_panel_blur_with_docked_popups(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        for symbol in (
            "copy_prepared_blur_to",
            "render_with_prepared_blur",
            "is_edge_panel_blur_node",
            "is_docked_panel_layer_namespace",
            "are_boxes_flush_adjacent",
            "find_docked_panel_for_popup",
            "collect_docked_popups_for_panel_local",
            "shared_blur_fb",
            "on_render_pass_end",
            "sfwbar-preview",
            "sfwbar-volume-osd",
            "kanso-volume",
            "GL_CALL(glEnable(GL_BLEND));",
            "GL_CALL(glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA));",
        ):
            self.assertIn(symbol, patch)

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
        notifications = (
            REPO_ROOT / "apps/kanso-notifications/crates/kanso-notifications-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        switcher = (
            REPO_ROOT / "apps/kanso-switcher/crates/kanso-switcher-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        volume = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        window_menu = (
            REPO_ROOT / "apps/kanso-window-menu/crates/kanso-window-menu-ui/src/style.rs"
        ).read_text(encoding="utf-8")

        for css in (gtk3, gtk4, sfwbar, notifications, switcher, volume, window_menu):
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

        # Native notification center and floating toast cards both have Acrylic outline + top bevel
        self.assertGreaterEqual(notifications.count("box-shadow: inset 0 2px 0 @kanso_top_bevel;"), 2)

        # Both horizontal and vertical switcher frames have Acrylic outline + top bevel
        self.assertGreaterEqual(switcher.count("box-shadow: inset 0 2px 0 @kanso_top_bevel;"), 2)

    def test_sfwbar_sets_explicit_layer_shell_namespace(self) -> None:
        patch = (REPO_ROOT / "packages/sfwbar/bar-namespace.patch").read_text(encoding="utf-8")
        self.assertIn('gtk_layer_set_namespace(GTK_WINDOW(self), "sfwbar");', patch)

    def test_sfwbar_docked_taskbar_menus_protrude_with_outline_gap(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'docked-bar-menus.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/docked-bar-menus.patch"', pkgbuild)
        self.assertIn("'docked-window-previews.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/docked-window-previews.patch"', pkgbuild)
        self.assertIn("'transparent-popup-shells.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/transparent-popup-shells.patch"', pkgbuild)

        transparent_patch = (
            REPO_ROOT / "packages/sfwbar/transparent-popup-shells.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "preview_win_draw_cb",
            "popup_win_draw_cb",
            "bartooltip_win_draw_cb",
            "gtk_widget_set_app_paintable(preview_win, TRUE)",
            "gtk_widget_set_app_paintable(win, TRUE)",
            'css_set_class(preview_box, "bar-docked", docked)',
        ):
            self.assertIn(symbol, transparent_patch)

        preview_patch = (
            REPO_ROOT / "packages/sfwbar/docked-window-previews.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "winpreview_set_docked_classes",
            "winpreview_update_bar_gap",
            "winpreview_clear_bar_gap",
            "bar_set_outline_gap",
            "bar_clear_outline_gap",
            "(btn_w - pop_w) / 2",
            "(btn_h - pop_h) / 2",
        ):
            self.assertIn(symbol, preview_patch)

        patch = (REPO_ROOT / "packages/sfwbar/docked-bar-menus.patch").read_text(encoding="utf-8")
        for symbol in (
            "bar_set_outline_gap",
            "bar_clear_outline_gap",
            "bar_dock_menu_bind",
            "bar_dock_menu_clear",
            "bar_dock_menu_compute_rect",
            "bar_dock_menu_resolve_origin",
            "gdk_window_get_position",
            "bar_draw",
            "kanso-outline-managed",
            "bar-docked-popup",
            "GDK_GRAVITY_SOUTH",
            "GDK_GRAVITY_EAST",
            "GDK_GRAVITY_WEST",
            "GDK_GRAVITY_NORTH",
        ):
            self.assertIn(symbol, patch)

        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        # Docked taskbar menus share bar background & border with zero margin
        self.assertIn(
            "menu.bar-docked,\nmenu#taskbar_menu.bar-docked {\n"
            "  background-color: @kanso_bg_bar;\n"
            "  border: 1px solid @kanso_border;\n"
            "  margin: 0px;\n"
            "  padding: 5px;\n"
            "}",
            sfwbar,
        )
        for edge, border_none, radius, bevel in (
            ("edge-bottom", "border-bottom: none;", "10px 10px 0px 0px", "inset 0 2px 0 @kanso_top_bevel"),
            ("edge-top", "border-top: none;", "0px 0px 10px 10px", "inset 0 -2px 0 @kanso_top_bevel"),
            ("edge-left", "border-left: none;", "0px 10px 10px 0px", "inset -2px 0 0 @kanso_top_bevel"),
            ("edge-right", "border-right: none;", "10px 0px 0px 10px", "inset 2px 0 0 @kanso_top_bevel"),
        ):
            self.assertIn(
                f"menu.bar-docked.{edge},\nmenu#taskbar_menu.bar-docked.{edge} {{\n"
                f"  {border_none}\n"
                f"  border-radius: {radius};\n"
                f"  box-shadow: {bevel};\n"
                f"}}",
                sfwbar,
            )
            self.assertIn(
                f"box#taskbar_preview_box.bar-docked.{edge} {{\n"
                f"  {border_none}\n"
                f"  border-radius: {radius};\n"
                f"  box-shadow: {bevel};\n"
                f"}}",
                sfwbar,
            )

        # Floating submenus, preview menus, and system-wide GTK3 context menus stay unchanged
        self.assertIn(
            "menu#taskbar_menu {\n"
            "  background-color: @kanso_bg_popover;\n"
            "  border: 1px solid @kanso_outline;\n"
            "  border-radius: 10px;\n"
            "  box-shadow: inset 0 2px 0 @kanso_top_bevel;",
            sfwbar,
        )
        gtk3 = (REPO_ROOT / "configs/skel/.config/gtk-3.0/gtk.css").read_text(encoding="utf-8")
        self.assertNotIn("bar-docked", gtk3)
        self.assertIn(
            "popover.background,\nmenu,\n.context-menu {\n"
            "    background-color: @kanso_bg_popover;\n"
            "    border: 1px solid @kanso_outline;",
            gtk3,
        )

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

    def test_volume_widget_removes_hover_tooltip_and_uses_protruding_scroll_osd(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'volume-scroll-osd.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/volume-scroll-osd.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/volume-scroll-osd.patch").read_text(encoding="utf-8")
        for symbol in (
            "bar_volume_osd_show",
            "bar_volume_osd_hide",
            "bar_volume_osd_hide_for_bar",
            "bar_volume_osd_fit_font",
            "bar_volume_osd_label_draw_cb",
            "bar_set_outline_gap",
            "bar_clear_outline_gap",
            "sfwbar-volume-osd",
            "bar_is_audio_widget",
            "gtk_widget_set_size_request(osd_box, osd_w, osd_h)",
        ):
            self.assertIn(symbol, patch)

        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        audio_block = sfwbar.split('class = "audio_btn"', 1)[1].split("\n  }", 1)[0]
        self.assertNotIn("tooltip =", audio_block)
        self.assertIn('action[ScrollUp] = VolumeCtl("sink-volume-clamped +5")', audio_block)
        self.assertIn('action[ScrollDown] = VolumeCtl("sink-volume-clamped -5")', audio_block)

        self.assertIn(
            "box#volume_osd {\n"
            "  background-color: @kanso_bg_bar;\n"
            "  border: 1px solid @kanso_border;\n"
            "  margin: 0px;\n"
            "  padding: 0px;\n"
            "}",
            sfwbar,
        )
        for edge, border_none, radius, bevel in (
            ("edge-bottom", "border-bottom: none;", "8px 8px 0px 0px", "inset 0 2px 0 @kanso_top_bevel"),
            ("edge-top", "border-top: none;", "0px 0px 8px 8px", "inset 0 -2px 0 @kanso_top_bevel"),
            ("edge-left", "border-left: none;", "0px 8px 8px 0px", "inset -2px 0 0 @kanso_top_bevel"),
            ("edge-right", "border-right: none;", "8px 0px 0px 8px", "inset 2px 0 0 @kanso_top_bevel"),
        ):
            self.assertIn(
                f"box#volume_osd.{edge} {{\n"
                f"  {border_none}\n"
                f"  border-radius: {radius};\n"
                f"  box-shadow: {bevel};\n"
                f"}}",
                sfwbar,
            )

    def test_volume_popup_protrudes_seamlessly_like_docked_tray_menus(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'docked-volume-popup.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/docked-volume-popup.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/docked-volume-popup.patch").read_text(
            encoding="utf-8"
        )
        for symbol in (
            "bar_set_volume_popup_geometry",
            "bar_clear_volume_popup_geometry",
            "bar_apply_volume_outline_gap_for_bar",
            "BAR_VOLUME_GAP_OWNER",
            "wf_ws_sync_volume_popup_geometry",
            "GTK_LAYER_SHELL_LAYER_TOP",
        ):
            self.assertIn(symbol, patch)

        style_rs = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        self.assertIn('("@kanso_bg_bar", "@kanso_border")', style_rs)
        self.assertIn("background-color: transparent;\n    padding: 10px 12px 12px 12px;", style_rs)

        taskbar_rs = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-core/src/taskbar.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("pub fn is_docked(&self) -> bool", taskbar_rs)
        self.assertIn("[10, 10, 0, 0]", taskbar_rs)
        self.assertIn("geo.anchor_bottom = true;", taskbar_rs)
        self.assertIn("geo.anchor_right = true;", taskbar_rs)

        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        fade_line = next(
            (line for line in wf.splitlines() if line.strip().startswith("fade_enabled_for")),
            "",
        )
        self.assertIn('!(app_id is "kanso-volume")', fade_line)
        self.assertIn('!(app_id is "sfwbar-volume-osd")', fade_line)

    def test_audio_widget_right_click_opens_protruding_context_menu(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'audio-context-menu.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/audio-context-menu.patch"', pkgbuild)

        patch = (REPO_ROOT / "packages/sfwbar/audio-context-menu.patch").read_text(
            encoding="utf-8"
        )
        for symbol in (
            "bar_is_audio_target",
            "barmenu_popup_audio",
            "BARMENU_MODE_AUDIO",
            "barmenu_find_audio_widget",
            "barmenu_audio_settings_cb",
            '"kanso-settings", "--page", "sound"',
            'barmenu_make_item("preferences-system-symbolic",\n+        NULL, TRUE, "Sound Settings")',
            "if(ev->button == 3 && bar_is_audio_widget(self))",
        ):
            self.assertIn(symbol, patch)

        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        audio_block = sfwbar.split('class = "audio_btn"', 1)[1].split("\n  }", 1)[0]
        self.assertNotIn("action[RightClick]", audio_block)
        self.assertIn('action[LeftClick] = Exec("kanso-volume toggle")', audio_block)


if __name__ == "__main__":
    unittest.main()
