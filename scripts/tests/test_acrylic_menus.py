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
        self.assertIn('!(app_id is "kanso-calendar-backdrop")', blur_line)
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
            "kanso-launcher",
            "kanso-notifications",
            "kanso-extruded-",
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
        self.assertIn("@define-color kanso_outline      rgba(0, 0, 0, 0.16);", dark)
        self.assertIn("@define-color kanso_shell_outline rgba(0, 0, 0, 0.16);", dark)
        self.assertIn("@define-color kanso_bg           rgba(246, 246, 246, 0.82);", light)
        self.assertIn("@define-color kanso_bg_elevated  rgba(255, 255, 255, 0.55);", light)
        self.assertIn("@define-color kanso_bg_bar       rgba(246, 246, 246, 0.88);", light)
        self.assertIn("@define-color kanso_bg_popover   rgba(250, 250, 250, 0.92);", light)
        self.assertIn("@define-color kanso_outline      rgba(0, 0, 0, 0.20);", light)
        self.assertIn("@define-color kanso_shell_outline rgba(0, 0, 0, 0.20);", light)

    def test_gtk_sfwbar_and_shell_overlays_have_acrylic_outline_and_top_bevel(self) -> None:
        gtk3 = (REPO_ROOT / "configs/skel/.config/kanso/gtk-3.0.css").read_text(encoding="utf-8")
        gtk4 = (REPO_ROOT / "configs/skel/.config/kanso/gtk-4.0.css").read_text(encoding="utf-8")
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

        for css in (gtk3, gtk4, sfwbar, notifications, switcher, window_menu):
            self.assertIn("border: 1px solid @kanso_shell_outline;", css)
            shadow = "box-shadow: inset 0 2px 0 @kanso_top_bevel"
            if css == window_menu:
                shadow += ",\n                0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow"
            self.assertIn(shadow + ";", css)
        # Verify inherited chrome in its canonical file and ensure each shell loads it.
        extruded = (REPO_ROOT / "configs/skel/.config/kanso/extruded.css").read_text(encoding="utf-8")
        self.assertIn("border-color: @kanso_shell_outline;", extruded)
        self.assertIn("box-shadow: inset 0px 2px 0 @kanso_top_bevel;", volume)

        # Native shell providers load at USER + 1 so active Kanso tokens always win cleanly
        calendar = (
            REPO_ROOT / "apps/kanso-calendar/crates/kanso-calendar-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        for app_css in (volume, calendar, notifications, window_menu):
            self.assertRegex(app_css, r"LiveStyle::(?:install|with_frame)\(")
        foundation = (REPO_ROOT / "apps/kanso-ui/src/foundation.rs").read_text(encoding="utf-8")
        self.assertIn("STYLE_PROVIDER_PRIORITY_USER + 1", foundation)

        # Taskbar bar window itself keeps plain material without a top bevel
        win_block = sfwbar.split("window {", 1)[1].split("}", 1)[0]
        self.assertIn("background-color: @kanso_bg_bar;", win_block)
        self.assertNotIn("kanso_top_bevel", win_block)

        # Taskbar calendar popup uses Acrylic glass + shell outline + top bevel when floating
        cal_block = sfwbar.split("grid#cal_popup_grid:not(.kanso-extruded) {", 1)[1].split("}", 1)[0]
        self.assertIn("background-color: @kanso_bg_popover;", cal_block)
        self.assertIn("border: 1px solid @kanso_shell_outline;", cal_block)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", cal_block)

        # Native notification center and floating toast cards have Acrylic outline + top bevel
        self.assertIn("box-shadow: inset 0px 2px 0 @kanso_top_bevel;", extruded)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", notifications)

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
        self.assertIn("'extruded-surfaces.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/extruded-surfaces.patch"', pkgbuild)
        self.assertIn("'live-appearance-tokens.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/live-appearance-tokens.patch"', pkgbuild)
        self.assertIn("'live-shell-geometry.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/live-shell-geometry.patch"', pkgbuild)
        self.assertIn("'shell-outline-token.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/shell-outline-token.patch"', pkgbuild)

        shell_outline_patch = (
            REPO_ROOT / "packages/sfwbar/shell-outline-token.patch"
        ).read_text(encoding="utf-8")
        self.assertIn('"kanso_shell_outline"', shell_outline_patch)

        live_geo_patch = (
            REPO_ROOT / "packages/sfwbar/live-shell-geometry.patch"
        ).read_text(encoding="utf-8")
        for sym in (
            "css_kanso_shell_radius",
            "css_reload_kanso_geometry_metrics",
            "geometry.css",
            "kanso-floating-bar",
            "u_radius",
        ):
            self.assertIn(sym, live_geo_patch)

        live_tokens_patch = (
            REPO_ROOT / "packages/sfwbar/live-appearance-tokens.patch"
        ).read_text(encoding="utf-8")
        for sym in (
            "css_load_active_kanso_tokens",
            "css_is_kanso_appearance_file",
            "css_schedule_extruded_reload",
            "kanso_top_bevel",
            "last_fit_has_bevel",
        ):
            self.assertIn(sym, live_tokens_patch)

        extruded_patch = (
            REPO_ROOT / "packages/sfwbar/extruded-surfaces.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "kanso_extrude_apply_classes",
            "kanso_extrude_anim_open",
            "kanso_extrude_anim_close",
            "kanso-extruded-shell",
            "kanso-extruded",
            "kanso-extruded-",
            "extruded.css",
            "bar_ext_extruded_clear_id",
            "popup_update_bar_gap",
        ):
            self.assertIn(symbol, extruded_patch)

        extruded_css = (
            REPO_ROOT / "configs/skel/.config/kanso/extruded.css"
        ).read_text(encoding="utf-8")
        self.assertIn("window.kanso-extruded-shell,", extruded_css)
        self.assertIn(".kanso-extruded {", extruded_css)
        self.assertIn("background-color: @kanso_bg_bar;", extruded_css)
        self.assertIn("border-color: @kanso_shell_outline;", extruded_css)
        for seam, border_prop, radius, bevel in (
            ("seam-bottom", "border-bottom-width: 0px;", "10px 10px 0px 0px", "inset 0px 2px 0 @kanso_top_bevel"),
            ("seam-top", "border-top-width: 0px;", "0px 0px 10px 10px", "inset 0px -2px 0 @kanso_top_bevel"),
            ("seam-left", "border-left-width: 0px;", "0px 10px 10px 0px", "inset -2px 0px 0 @kanso_top_bevel"),
            ("seam-right", "border-right-width: 0px;", "10px 0px 0px 10px", "inset 2px 0px 0 @kanso_top_bevel"),
        ):
            self.assertIn(
                f".kanso-extruded.{seam} {{\n"
                f"    {border_prop}\n"
                f"    border-radius: {radius};\n"
                f"    box-shadow: {bevel};\n"
                f"}}",
                extruded_css,
            )

        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        # No legacy taskbar-specific .bar-docked / .edge-* overrides remain in sfwbar.config
        self.assertNotIn(".bar-docked", sfwbar)
        self.assertNotIn("edge-bottom", sfwbar)

        # Floating submenus, preview menus, and system-wide GTK3 context menus use @kanso_shell_outline
        self.assertIn(
            "menu#taskbar_menu:not(.kanso-extruded) {\n"
            "  background-color: @kanso_bg_menu;\n"
            "  border: 1px solid @kanso_shell_outline;\n"
            "  border-radius: 10px;\n"
            "  box-shadow: inset 0 2px 0 @kanso_top_bevel;",
            sfwbar,
        )
        gtk3 = (REPO_ROOT / "configs/skel/.config/kanso/gtk-3.0.css").read_text(encoding="utf-8")
        gtk4 = (REPO_ROOT / "configs/skel/.config/kanso/gtk-4.0.css").read_text(encoding="utf-8")
        self.assertIn('@import url("extruded.css");', gtk3)
        self.assertIn('@import url("extruded.css");', gtk4)
        self.assertNotIn("bar-docked", gtk3)
        self.assertIn(
            ".csd popover.background,\npopover.background {\n"
            "    background-color: @kanso_bg_popover;\n"
            "    border: 1px solid @kanso_shell_outline;",
            gtk3,
        )
        self.assertIn(".csd.popup decoration {", gtk3)
        self.assertIn(
            ".csd menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),",
            gtk3,
        )
        geom = (REPO_ROOT / "configs/skel/.config/kanso/geometry.css").read_text(encoding="utf-8")
        self.assertIn(
            ".csd menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded),",
            geom,
        )
        self.assertIn(
            "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem,",
            geom,
        )

    def test_kanso_launcher_uses_native_gtk_menu_xdg_popup_with_acrylic_chrome(self) -> None:
        win_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        style_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/style.rs"
        ).read_text(encoding="utf-8")

        self.assertIn("popup_at_rect", win_rs)
        self.assertIn("popup_menu_open", win_rs)
        self.assertIn("menu.kanso-context-menu", style_rs)
        self.assertIn("LiveStyle::with_frame", style_rs)
        self.assertIn("border-color: @kanso_shell_outline;", (REPO_ROOT / "configs/skel/.config/kanso/extruded.css").read_text())
        shared = (REPO_ROOT / "configs/skel/.config/kanso/extruded.css").read_text()
        self.assertIn("background-color: @kanso_bg_menu;", shared)
        self.assertIn("border: 1px solid @kanso_shell_outline;", shared)
        self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", shared)
        self.assertNotIn("mix(@kanso_bg_popover", style_rs)
        self.assertNotIn("window.popup decoration", style_rs)

    def test_kanso_launcher_dynamic_bevel_side_syncs_with_taskbar_edge(self) -> None:
        taskbar_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-core/src/taskbar.rs"
        ).read_text(encoding="utf-8")
        win_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        extrude_rs = (
            REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/extrude.rs"
        ).read_text(encoding="utf-8")

        self.assertIn("pub enum BevelSide", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Top", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Bottom", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Right", taskbar_rs)
        self.assertIn("bevel_side: BevelSide::Left", taskbar_rs)
        self.assertIn("pub fn is_extruded(&self) -> bool", taskbar_rs)
        self.assertIn("kanso-launcher-bevel-overlay", win_rs)
        self.assertIn("ExtrudeAnimator", win_rs)
        self.assertIn("kanso-extruded-bevel", extrude_rs)
        self.assertIn("bevel-overlay-host", extrude_rs)
        self.assertIn("apply_extruded_classes", extrude_rs)

    def test_wayfire_blur_patch_has_opaque_region_fast_path(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        self.assertIn("compute_blur_opaque_info", patch)
        self.assertIn("map_blur_node_to_root", patch)
        self.assertIn("strict_opaque", patch)
        self.assertIn("needs_blur", patch)
        self.assertIn("compute_visibility(wf::output_t *output, wf::regionf_t& visible)", patch)
        self.assertIn("workarounds/enable_opaque_region_damage_optimizations", patch)

    def test_wayfire_blur_patch_renders_opaque_views_solid_without_blur(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        for symbol in (
            'name="opaque_views"',
            'name="opaque_background_color"',
            "solid_opaque_fragment_shader",
            "render_solid_opaque",
            "is_view_opaque_backed",
            "compute_child_transformer_alpha",
            "parse_simple_app_id_contains_list",
            "wlr_xdg_popup_try_from_wlr_surface",
            "wf::wl_surface_to_wayfire_view",
        ):
            self.assertIn(symbol, patch)

        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        self.assertIn(
            'opaque_views = app_id contains "mpv" | app_id contains "imv" | app_id contains "firefox"',
            wf,
        )
        self.assertIn("opaque_background_color = 0.086 0.086 0.086 1.000", wf)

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

        extruded_css = (
            REPO_ROOT / "configs/skel/.config/kanso/extruded.css"
        ).read_text(encoding="utf-8")
        self.assertIn("box#volume_osd {\n  padding: 0px;\n}", sfwbar)
        for seam, radius in (
            ("seam-bottom", "10px 10px 0px 0px"),
            ("seam-top", "0px 0px 10px 10px"),
            ("seam-left", "0px 10px 10px 0px"),
            ("seam-right", "10px 0px 0px 10px"),
        ):
            self.assertIn(
                f".kanso-extruded.compact.{seam} {{\n    border-radius: {radius};\n}}",
                extruded_css,
            )

    def test_volume_osd_hover_leave_syncs_child_button_and_bar_leave(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'volume-osd-hover-leave.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/volume-osd-hover-leave.patch"', pkgbuild)

        patch = (
            REPO_ROOT / "packages/sfwbar/volume-osd-hover-leave.patch"
        ).read_text(encoding="utf-8")
        for token in (
            "base_widget_schedule_hover_leave",
            "base_widget_hover_leave_idle_cb",
            "GDK_PRIORITY_EVENTS + 1",
            "bar_volume_osd_set_hover_anchor",
            "bar_volume_osd_leave_for_bar",
            "bar_volume_osd_close_current",
        ):
            self.assertIn(token, patch)

    def test_volume_popup_protrudes_seamlessly_like_docked_tray_menus(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'docked-volume-popup.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/docked-volume-popup.patch"', pkgbuild)
        self.assertIn("'extruded-surfaces.patch'", pkgbuild)

        extrude_rs = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-ui/src/extrude.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("ExtrudeAnimator", extrude_rs)
        self.assertIn("apply_extruded_classes", extrude_rs)

        style_rs = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-ui/src/style.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("LiveStyle::with_frame", style_rs)
        foundation = (REPO_ROOT / "apps/kanso-ui/src/foundation.rs").read_text(encoding="utf-8")
        self.assertIn('layer("extruded.css", FALLBACK_EXTRUDED)', foundation)
        self.assertIn("background-color: transparent;\n    padding: 10px 12px 12px 12px;", style_rs)

        taskbar_rs = (
            REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-core/src/taskbar.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("pub fn is_extruded(&self) -> bool", taskbar_rs)
        self.assertIn("[10, 10, 0, 0]", taskbar_rs)
        self.assertIn("geo.anchor_bottom = true;", taskbar_rs)
        self.assertIn("geo.anchor_right = true;", taskbar_rs)

        wf = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        fade_line = next(
            (line for line in wf.splitlines() if line.strip().startswith("fade_enabled_for")),
            "",
        )
        self.assertIn('!(app_id is "kanso-volume")', fade_line)
        self.assertIn('!(app_id is "kanso-extruded-calendar")', fade_line)
        self.assertIn('!(app_id is "sfwbar-volume-osd")', fade_line)
        self.assertIn('!(app_id is "kanso-launcher")', fade_line)
        self.assertIn('!(app_id is "kanso-notifications")', fade_line)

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

    def test_extruded_surfaces_fade_content_and_close_on_icon_release(self) -> None:
        for app in ("kanso-volume", "kanso-launcher", "kanso-notifications", "kanso-calendar"):
            extrude_rs = (
                REPO_ROOT / f"apps/{app}/crates/{app}-ui/src/extrude.rs"
            ).read_text(encoding="utf-8")
            self.assertIn("pub fn content_alpha_for_progress(progress: f64) -> f64", extrude_rs)
            self.assertIn("cr.push_group()", extrude_rs)
            self.assertIn("paint_with_alpha", extrude_rs)

        patch = (REPO_ROOT / "packages/sfwbar/extruded-surfaces.patch").read_text(
            encoding="utf-8"
        )
        for symbol in (
            "kanso_extrude_content_alpha",
            "kanso_extrude_anim_attach_surface",
            "extrude_anim_draw_cb",
            "gtk_container_propagate_draw(GTK_CONTAINER(win), child, cr)",
            "extrude_anim_surface_draw_cb",
            "extrude_anim_sync_menu_opacity",
            "bar_ensure_wl_pointer",
            "bar_wl_pointer_on_bar",
            "origin_from_final",
            "bar_dock_menu_set_anchor",
            "bar_dock_menu_close_animated",
            "bar_menu_event_hits_anchor",
            "kanso_extrude_anim_attach_surface(osd_win, osd_box)",
            "kanso_extrude_anim_attach_surface(preview_win, preview_box)",
            "kanso_extrude_anim_attach_surface(popup, surface)",
            "kanso_extrude_anim_attach_surface(ref->toplevel, menu)",
            "winpreview_gl_view_snapshot_cairo",
            "gl_ensure_snap_fbo_locked",
            "winpreview_gl_render_locked",
            "preview_card_update_gl_snapshot",
            "winpreview_snapshot_all_gl",
            "WINPREVIEW_REVEAL_TIMEOUT_MS",
            "winpreview_all_captures_ready",
            "winpreview_reveal_now",
            "winpreview_reveal_idle_cb",
            "winpreview_check_reveal_ready",
            "if(reveal_pending)\n+    return FALSE;",
            "winpreview_detach_all_gl();\n+      kanso_extrude_anim_open(preview_win,",
        ):
            self.assertIn(symbol, patch)

        # css_widget_cascade(preview_win, NULL) calls gtk_widget_show() on the
        # toplevel window; it must be removed from pre-capture setup in
        # winpreview_present() and run only after kanso_extrude_anim_open() in
        # winpreview_reveal_now() so wl_subsurfaces never mount before extrusion.
        self.assertIn("-    css_widget_cascade(preview_win, NULL);", patch)
        self.assertIn("+    css_widget_cascade(preview_win, NULL);\n+    gtk_widget_show(preview_win);", patch)

    def test_sfwbar_window_preview_surface_highlight_and_borderless_thumbnail(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'preview-surface-highlight.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/preview-surface-highlight.patch"', pkgbuild)

        patch = (
            REPO_ROOT / "packages/sfwbar/preview-surface-highlight.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "KansoExtrudeSurfaceOverlayCb",
            "kanso_extrude_anim_set_surface_overlay",
            "preview_box_draw_surface_highlights_cb",
            "winpreview_paint_card_surface_highlight",
            "winpreview_create_seam_fade_mask",
            "cairo_rounded_rect_corners",
            "cairo_pattern_create_linear",
            "cairo_push_group(cr);",
            "cairo_pop_group_to_source(cr);",
            "cairo_mask(cr, seam_fade);",
            "winpreview_card_reset_provider",
            "kanso_extrude_anim_set_surface_overlay(preview_win,",
            "padding_box",
            "bevel_dx",
            "bevel_dy",
            '-  /* Subtle hairline frame around thumbnail */',
            '-  "  float border = clamp(outer_mask - inner_mask, 0.0, 1.0);\\n"',
        ):
            self.assertIn(symbol, patch)

        sfwbar = (REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config").read_text(
            encoding="utf-8"
        )
        self.assertIn(
            "box#taskbar_preview_card {\n  background-color: transparent;\n  border: none;\n  border-radius: 0px;\n  padding: 0px;\n}",
            sfwbar,
        )
        self.assertNotIn("box#taskbar_preview_card.hover", sfwbar)
        self.assertNotIn("box#taskbar_preview_card.focused", sfwbar)

        winprev_patch = (
            REPO_ROOT / "packages/sfwbar/window-previews.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("+#define WINPREVIEW_SHOW_DELAY_MS 500", winprev_patch)
        self.assertIn("+#define WINPREVIEW_SWITCH_DELAY_MS 300", winprev_patch)
        self.assertIn("+#define WINPREVIEW_PEEK_DELAY_MS 500\n", winprev_patch)
        self.assertIn("+  peek_timer = g_timeout_add(WINPREVIEW_PEEK_DELAY_MS,", winprev_patch)

        self.assertFalse(
            (REPO_ROOT / "packages/sfwbar/preview-skip-focused.patch").exists()
        )
        self.assertNotIn("preview-skip-focused.patch", pkgbuild)

    def test_sfwbar_window_preview_thumbnail_margin_box_rounding(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("'preview-thumb-margin-box.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/preview-thumb-margin-box.patch"', pkgbuild)

        patch = (
            REPO_ROOT / "packages/sfwbar/preview-thumb-margin-box.patch"
        ).read_text(encoding="utf-8")
        for symbol in (
            "preview_thumb_get_content_box",
            "gtk_style_context_get_margin",
            "alloc_w - margin.left - margin.right",
            "alloc_h - margin.top - margin.bottom",
            "gtk_widget_translate_coordinates(card->thumb_area, preview_win,",
            "+      tx, ty, &wx, &wy))",
            "cairo_translate(cr, (gdouble)tx, (gdouble)ty);",
            "cairo_rounded_rect(cr, (gdouble)tx, (gdouble)ty, (gdouble)aw, (gdouble)ah, 6.0);",
        ):
            self.assertIn(symbol, patch)

    def test_calendar_widget_lifecycle_bevel_scroll_and_sfwbar_wiring(self) -> None:
        win_rs = (
            REPO_ROOT / "apps/kanso-calendar/crates/kanso-calendar-ui/src/window.rs"
        ).read_text(encoding="utf-8")
        # Close animation callback receives `opened == false` on retraction; must finish_hide when !opened.
        self.assertIn("self.extrude_anim.close(seam, move |opened| {", win_rs)
        self.assertIn("if !opened {", win_rs)
        self.assertIn("st.finish_hide();", win_rs)
        # Bevel overlay must be a GtkBox (not DrawingArea) so CSS .kanso-extruded-bevel renders.
        self.assertIn("bevel_overlay: GtkBox,", win_rs)
        # Backdrop cutout must queue_draw after input_shape_combine_region so Wayland commits it.
        self.assertIn(
            "if self.backdrop.is_mapped() {\n            self.backdrop.queue_draw();\n        }",
            win_rs,
        )
        # Calendar pane wrapped in EventBox for wheel scrolling and rows wrapped for GTK3 hover.
        self.assertIn("cal_event_box.connect_scroll_event", win_rs)
        self.assertIn("fn wrap_hover_row", win_rs)
        # Sibling overlay mutual exclusion on open.
        self.assertIn("send_sibling_hide(&self.paths.notifications_socket_path());", win_rs)
        self.assertIn("send_sibling_hide(&self.paths.volume_socket_path());", win_rs)
        self.assertIn("send_sibling_hide(&self.paths.launcher_socket_path());", win_rs)

        # Transient submenus/popovers/zoom reset cleanly on hide/reopen.
        self.assertIn("fn reset_transient_submenus_instant(&mut self)", win_rs)
        self.assertIn("self.reset_transient_submenus_instant();", win_rs)
        # Continuous VSync Cairo calendar canvas with direct Month/Year pickers & interactive footer.
        self.assertIn("calendar_canvas: CalendarCanvas,", win_rs)
        self.assertIn("month_pill_btn.connect_clicked", win_rs)
        self.assertIn("year_pill_btn.connect_clicked", win_rs)
        self.assertIn("footer_plans_btn.connect_clicked", win_rs)
        canvas_rs = (
            REPO_ROOT / "apps/kanso-calendar/crates/kanso-calendar-ui/src/calendar_canvas.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("pub fn handle_scroll_event(", canvas_rs)
        self.assertIn("scroll_month_bracket(", canvas_rs)

        cal_patch = (REPO_ROOT / "packages/sfwbar/calendar-widget.patch").read_text(encoding="utf-8")
        self.assertIn('-  include("cal.widget")', cal_patch)
        self.assertIn('+    action = Exec("kanso-calendar toggle")', cal_patch)
        # Taskbar clock formats weekday/month names in the Display Language, not LC_TIME Regional Formats.
        self.assertIn("+      time_loc = newlocale(LC_TIME_MASK, disp_loc, (locale_t)0);", cal_patch)
        self.assertIn("+      prev_loc = uselocale(time_loc);", cal_patch)

    def test_kawase_reuses_buffers_across_mosaic_sizes_and_pyramid_levels(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))

        # A changing window crop must not resize either buffer on every frame.
        self.assertIn("result.allocate(degraded_size(wf::dimensions(source_box), degrade))", code)
        self.assertRegex(
            code, r'if \(algorithm_name != "kawase"\)\s*\{\s*out\.allocate\(\{width, height\}\);'
        )
        self.assertIn("glViewport(0, 0, width, height)", code)
        pyramid = code.split("int blur_fb0(", 1)[1].split("int get_alignment()", 1)[0]
        before, levels = pyramid.split("auto draw_level =", 1)
        self.assertIn("fb[1].allocate(capacity);", before)
        self.assertNotIn(".allocate(", levels)
        self.assertIn("draw_level(0, i, i % 2);", levels)
        self.assertIn("draw_level(1, i, 1 - i % 2);", levels)

    def test_kawase_only_samples_written_pixels_in_reused_buffers(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))

        # Linear filtering needs the last texel's center, even on a 1px mip.
        self.assertIn("(active.width - 0.5f) * u, (active.height - 0.5f) * v", code)
        self.assertIn("min(pos * input_bounds.xy, input_bounds.zw)", code)
        self.assertIn("min(uvpos[1] * bg_bounds.xy, bg_bounds.zw)", code)
        self.assertIn('uniform4f("input_bounds", sample_bounds(input, capacity))', code)
        self.assertIn("input = {w, h};", code)
        self.assertIn('uniform4f("bg_bounds", sample_bounds(crop, fb[0].get_size()))', code)
        # A docked popup shares just the active pre-panel crop.
        copy = code.split("bool wf_blur_base::copy_prepared_blur_to(", 1)[1].split("return true;", 1)[0]
        self.assertIn("const auto sz = crop_size(", copy)
        self.assertIn("dst.allocate(sz)", copy)

    def test_acrylic_shares_restore_storage_only_on_the_outer_target(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        backup = patch.split("*backup_for(", 1)[1].split("uint64_t current_pass_id", 1)[0]
        self.assertIn("stack.size() == 1", backup)
        self.assertIn("stack.back().first->get_target().get_buffer() == target.get_buffer()", backup)
        self.assertIn("size.width >= need.width && size.height >= need.height", backup)
        self.assertIn("return &saved_output;", backup)
        self.assertIn("fallback.get_size() == need ? &fallback : nullptr", backup)
        self.assertIn("pass_state.saved_output.free()", patch)

    def test_acrylic_culls_only_fully_covered_direct_repaints(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        cull = patch.split("void cull_covered_repaint(", 1)[1].split("damage.clear();", 1)[0]
        self.assertIn("info.valid && !info.has_identity_2d", cull)
        self.assertIn("target.is_integer_scale() && !target.subbuffer", cull)
        self.assertIn("(damage ^ info.strict_opaque).empty()", cull)
        self.assertIn("(damage ^ info.surface_opaque).empty()", cull)
        self.assertEqual(patch.count("cull_covered_repaint(damage, target, opaque_info);"), 2)

    def test_maximized_backdrop_invalidates_on_independent_scene_changes(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))
        cache = code.split("struct backdrop_t", 1)[1].split("bool can_reuse_backdrop", 1)[0]
        # A simultaneous background commit can be fully contained in the
        # video damage. Comparing the output rectangles alone is insufficient.
        self.assertIn("connection_t<node_damage_signal> on_damage", cache)
        self.assertIn("connection_t<root_node_update_signal> on_update", cache)
        self.assertIn("if (node == foreground)", cache)
        self.assertIn("node->connect(&on_damage)", cache)
        self.assertIn("observe(ch.get(), foreground)", cache)
        prepare = cache.split("bool prepare(", 1)[1].split("void transfer(", 1)[0]
        self.assertIn("on_damage.disconnect()", prepare)
        self.assertIn("observe(root, foreground)", prepare)
        self.assertIn("dirty || geometry != target.geometry", prepare)
        self.assertIn("!pixman_region32_equal(pixels.to_pixman(), region.to_pixman())", prepare)
        self.assertLess(prepare.index("valid = false;"), prepare.index("? RESTORE : CAPTURE"))
        self.assertIn("valid && (buffer.get_size() == target.get_size())", prepare)

    def test_maximized_backdrop_only_captures_after_lower_blur_on_the_main_output(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))
        eligible = code.split("bool can_reuse_backdrop(", 1)[1].split("void schedule_instructions", 1)[0]
        for guard in (
            "!info.valid || info.has_identity_2d",
            "!target.is_integer_scale() || target.subbuffer",
            "target.wl_transform != WL_OUTPUT_TRANSFORM_NORMAL",
            "_shown_on->is_hdr()",
            "self->cached_damage.empty() || stack.size() != 1",
            "stack.back().first->get_target().get_buffer() != target.get_buffer()",
            "tiled_edges == wf::TILED_EDGES_ALL",
            "view == wf::get_core().seat->get_active_view()",
            "can_activate_plugin(wf::CAPABILITY_MANAGE_COMPOSITOR)",
            "get_target_framebuffer().get_buffer() == target.get_buffer()",
        ):
            self.assertIn(guard, eligible)
        self.assertIn("!use_opaque_optimizations && can_reuse_backdrop(target, opaque_info)", code)
        transfer = code.split("struct backdrop_t", 1)[1].split("bool can_reuse_backdrop", 1)[0]
        self.assertLess(transfer.index("state.last_blur_pass_id != id"), transfer.index("buffer.allocate("))
        self.assertIn("get_active_render_pass_state().last_blur_pass_id = cur_pass_id;", code)
        # Restore the lower scene before applying this frame's solid backing.
        draw = code.split("if (this->opaque_backing_pass)", 1)[1]
        self.assertLess(draw.index("backdrop->transfer(data)"), draw.index("render_solid_opaque("))

    def test_acrylic_preserves_blur_samples_when_clipping_the_blend(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))
        clip = code.index("we_repaint &= geometry_from_pixman_box(damage.get_extents());")
        self.assertLess(code.index("calculate_translucent_damage(target, we_repaint, opaque_info)"), clip)
        self.assertLess(code.index("sample_extents{geometry_from_pixman_box(we_repaint.get_extents())}"), clip)
        self.assertLess(code.index("if (target.is_integer_scale() && !target.subbuffer)"), clip)
        self.assertLess(clip, code.index("damage |= save_and_damage_region;"))
        self.assertIn("self->cached_damage.empty() && buffer.get_buffer()", code)
        self.assertIn("size.width == std::ceil(logical.width * scale)", code)
        self.assertIn("size.height == std::ceil(logical.height * scale)", code)

    def test_kawase_sets_sampling_once_per_buffer_and_skips_invisible_blends(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))
        pyramid = code.split("int blur_fb0(", 1)[1].split("int get_alignment()", 1)[0]
        setup, levels = pyramid.split("auto draw_level =", 1)
        self.assertIn("for (auto& buffer : fb)", setup)
        self.assertIn("glDisable(GL_SCISSOR_TEST)", setup)
        self.assertIn("GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE", setup)
        self.assertNotIn("glTexParameteri", levels)
        sample = code.index("vec4 bp = texture2D(bg_texture")
        self.assertLess(code.index("if (wp.a == 1.0)"), sample)
        self.assertLess(code.index("if (blur_weight == 0.0)"), sample)

    def test_blur_aligned_sample_extents_and_empty_damage_guard(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        # Regular glass views must expand save_and_damage_region to copy_region's aligned
        # bounding box so partial/concave repaints and hover rings never bleed into blur.
        self.assertIn(
            "if (!has_repainting_popup && (padded_region & target.geometry).empty())",
            patch,
        )
        self.assertIn("else if (!we_repaint.empty())", patch)
        self.assertIn(
            "wf::regionf_t sample_extents{geometry_from_pixman_box(we_repaint.get_extents())};",
            patch,
        )
        self.assertIn(
            "calculate_damage_padding(target, self->provider()->get_alignment()) + 1;",
            patch,
        )
        self.assertIn("if (!saved_region.empty())", patch)

    def test_blur_reuses_untransformed_texture_and_skips_opaque_scale_blur(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/acrylic-kawase.patch").read_text(encoding="utf-8")
        code = "\n".join(line[1:] for line in patch.splitlines() if line.startswith(("+", " ")))

        # Direct 2D pass-through reuses the constant untransformed foreground texture
        # during scale/geometric 2D transforms without reallocating per frame, while
        # leaving static alpha-only transforms on the standard recovery-tested path.
        self.assertIn("bool use_direct_pass_through() const", code)
        self.assertIn("return valid && (has_scale_transformer || has_geom_2d);", code)
        self.assertIn("get_direct_2d_texture(", code)
        self.assertIn("set_source_sampling(view_alpha, contents);", code)
        self.assertIn("uniform int src_tap_mode;", code)
        self.assertIn("uniform float view_alpha;", code)

        # Invisible views (alpha <= 1e-4, e.g. minimized windows on Super+Tab frame 1)
        # must skip scheduling blur, save/restore blits, and allocations.
        self.assertIn("if (!can_host_popup && compute_child_transformer_alpha(self.get()) <= 1e-4f)", code)

        # Axis-aligned 2D transforms map opaque regions forward while keeping
        # explicit non-scale alpha blur active and disabling lower-layer culling.
        self.assertIn("if (alpha < 1.0f - 1e-4f && child != scale_ptr)", code)
        self.assertIn("info.has_2d_transform = true;", code)
        self.assertIn("info.strict_opaque.clear();", code)
        self.assertIn("!info.has_2d_transform", code)


if __name__ == "__main__":
    unittest.main()
