"""Regression tests for Kanso OS macOS-style Wayfire scale mosaic overview."""

from __future__ import annotations

import hashlib
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
THEME_CLI = REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle"


def _theme_env() -> dict[str, str]:
    env = dict(os.environ)
    if not env.get("KANSO_SETTINGS_BIN"):
        for cand in (
            REPO_ROOT / "apps" / "kanso-settings" / "target" / "debug" / "kanso-settings",
            REPO_ROOT / "apps" / "kanso-settings" / "target" / "release" / "kanso-settings",
        ):
            if cand.is_file() and os.access(cand, os.X_OK):
                env["KANSO_SETTINGS_BIN"] = str(cand)
                break
    return env


class TestScaleMosaicConfigAndPatch(unittest.TestCase):
    def test_wayfire_ini_binds_super_tab_mosaic_with_minimized_and_hover_pill(self) -> None:
        wf_text = (REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini").read_text(
            encoding="utf-8"
        )
        section = ""
        scale_keys: dict[str, str] = {}
        for line in wf_text.splitlines():
            stripped = line.strip()
            if stripped.startswith("[") and stripped.endswith("]"):
                section = stripped[1:-1]
                continue
            if section == "scale" and stripped and not stripped.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                scale_keys[k.strip()] = v.strip()

        self.assertEqual(scale_keys.get("toggle"), "<super> KEY_TAB")
        self.assertEqual(scale_keys.get("layout_mode"), "mosaic")
        # A finite initial slope avoids the large opening step of circle easing.
        self.assertEqual(scale_keys.get("duration"), "240ms cubic-bezier 0.25 0.2 0.4 1")
        self.assertEqual(scale_keys.get("include_minimized"), "true")
        self.assertEqual(scale_keys.get("allow_zoom"), "false")
        self.assertEqual(scale_keys.get("click_empty_close"), "true")
        self.assertEqual(scale_keys.get("show_close_button"), "true")
        self.assertEqual(scale_keys.get("show_app_icon"), "true")
        self.assertEqual(scale_keys.get("show_workspace_selector"), "true")
        self.assertEqual(scale_keys.get("workspace_selector_position"), "bottom_right")
        self.assertEqual(scale_keys.get("title_overlay"), "mouse")
        self.assertEqual(scale_keys.get("title_position"), "top")
        self.assertEqual(scale_keys.get("title_font"), "Google Sans Bold")
        self.assertEqual(scale_keys.get("inactive_alpha"), "1.0")
        self.assertIn("highlight_color", scale_keys)
        self.assertEqual(scale_keys.get("close_hover_color"), "0.882 0.114 0.282 0.940")
        self.assertIn("backdrop_color", scale_keys)

    def test_mosaic_direction_keys_are_local_and_reuse_vswitch(self) -> None:
        ini = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        scale = ini.split("[scale]\n", 1)[1].split("\n[", 1)[0].splitlines()
        vswitch = ini.split("[vswitch]\n", 1)[1].split("\n[", 1)[0].splitlines()
        patch = (REPO_ROOT / "packages/wayfire/scale-mosaic.patch").read_text(encoding="utf-8")
        directions = {"left": (-1, 0), "right": (1, 0), "up": (0, -1), "down": (0, 1)}
        for direction, (dx, dy) in directions.items():
            with self.subTest(direction=direction):
                key = f"KEY_{direction.upper()}"
                option = f"workspace_{direction}"
                self.assertIn(f"{option} = <super> {key}", scale)
                self.assertIn(f"binding_{direction} = <ctrl> <super> {key}", vswitch)
                self.assertIn(f'<option name="{option}" type="key">', patch)
                self.assertIn(f'"scale/{option}"}}, {{{dx}, {dy}}}', patch)

        self.assertIn("handle_dir(binding.direction, nullptr, false, user_cb)", patch)
        self.assertIn("&focus->keyboard_interaction() != this", patch)
        self.assertIn("ev->mode = wf::input_event_processing_mode_t::IGNORE;", patch)

    def test_space_and_enter_confirm_the_same_mosaic_selection(self) -> None:
        patch = (REPO_ROOT / "packages/wayfire/scale-mosaic.patch").read_text(encoding="utf-8")
        handler = patch.split("if (ev.keycode == KEY_ENTER || ev.keycode == KEY_SPACE)", 1)[1]
        selection = handler.split("return;", 1)[0]
        self.assertIn("auto target = show_title.get_hovered_view();", selection)
        self.assertIn("target = current_focus_view;", selection)
        self.assertIn("current_focus_view = wf::find_topmost_parent(target);", selection)
        self.assertIn("user_selected_view = true;", selection)
        self.assertIn("+                deactivate();", selection)

    def test_scale_opening_patch_follows_layout_and_icon_patches(self) -> None:
        package = REPO_ROOT / "packages" / "wayfire"
        patch = package / "scale-opening.patch"
        pkgbuild = (package / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn(f"'{patch.name}'", pkgbuild)
        self.assertIn(f"'{hashlib.blake2b(patch.read_bytes()).hexdigest()}'", pkgbuild)
        apply = pkgbuild.index('patch -Np1 -i "${srcdir}/scale-opening.patch"')
        for prerequisite in ("scale-mosaic.patch", "scale-app-icons.patch", "scale-taskbar.patch"):
            self.assertLess(pkgbuild.index(f'patch -Np1 -i "${{srcdir}}/{prerequisite}"'), apply)
        patch_text = patch.read_text(encoding="utf-8")
        # First opening/closing repaint at t=0 must not issue redundant no-op transform updates.
        self.assertIn("if (std::fabs(backdrop_node->color.a - target_a) > 1e-4)", patch_text)
        self.assertIn("const bool changed = hiding_done ||", patch_text)

    def test_wayfire_pkgbuild_wires_scale_dnd_hover_switch_patch_with_valid_b2sum(self) -> None:
        patch_path = REPO_ROOT / "packages" / "wayfire" / "scale-dnd-hover-switch.patch"
        pkgbuild_text = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertTrue(
            patch_path.is_file(), "packages/wayfire/scale-dnd-hover-switch.patch is missing"
        )
        digest = hashlib.blake2b(patch_path.read_bytes()).hexdigest()
        self.assertIn("'scale-dnd-hover-switch.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/scale-dnd-hover-switch.patch"', pkgbuild_text)

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn('name="dnd_hover_switch_delay"', patch_text)
        self.assertIn("dnd_hover_tracker_t", patch_text)
        self.assertIn("should_force_release_buttons_on_leave", patch_text)
        self.assertIn("should_resume_dnd_grab_on_surface_enter", patch_text)
        self.assertIn("should_forward_release_to_active_drag", patch_text)
        self.assertIn("should_clear_surface_pointer_or_drag_focus", patch_text)
        self.assertIn("drag-grab-handoff-test", patch_text)

    def test_wayfire_pkgbuild_wires_vswitch_ipc_during_scale_patch_with_valid_b2sum(self) -> None:
        patch_path = REPO_ROOT / "packages" / "wayfire" / "vswitch-ipc-during-scale.patch"
        pkgbuild_text = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertTrue(
            patch_path.is_file(), "packages/wayfire/vswitch-ipc-during-scale.patch is missing"
        )
        digest = hashlib.blake2b(patch_path.read_bytes()).hexdigest()
        self.assertIn("'vswitch-ipc-during-scale.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/vswitch-ipc-during-scale.patch"', pkgbuild_text)

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("ipc_set_workspace_required_caps", patch_text)
        self.assertIn('wo->is_plugin_active("scale")', patch_text)
        self.assertIn("scale-vswitch-ipc-test", patch_text)
        self.assertIn("layout_all_workspaces(false);", patch_text)

    def test_wayfire_pkgbuild_wires_scale_app_icons_patch_with_valid_b2sum(self) -> None:
        patch_path = REPO_ROOT / "packages" / "wayfire" / "scale-app-icons.patch"
        pkgbuild_text = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertTrue(
            patch_path.is_file(), "packages/wayfire/scale-app-icons.patch is missing"
        )
        digest = hashlib.blake2b(patch_path.read_bytes()).hexdigest()
        self.assertIn("'scale-app-icons.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/scale-app-icons.patch"', pkgbuild_text)
        self.assertIn("'librsvg'", pkgbuild_text)
        self.assertIn("'gdk-pixbuf2'", pkgbuild_text)

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn('name="show_app_icon"', patch_text)
        self.assertIn("compute_icon_badge_metrics", patch_text)
        self.assertIn("ensure_badge_texture", patch_text)
        self.assertIn("scale_app_icon_cache_t", patch_text)
        self.assertIn("view_app_id_changed_signal", patch_text)
        self.assertIn("scale-app-icon-test", patch_text)

    def test_wayfire_pkgbuild_wires_scale_mosaic_patch_with_valid_b2sum(self) -> None:
        patch_path = REPO_ROOT / "packages" / "wayfire" / "scale-mosaic.patch"
        pkgbuild_text = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertTrue(patch_path.is_file(), "packages/wayfire/scale-mosaic.patch is missing")
        digest = hashlib.blake2b(patch_path.read_bytes()).hexdigest()
        self.assertIn("'scale-mosaic.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/scale-mosaic.patch"', pkgbuild_text)

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("compute_mosaic_slots", patch_text)
        self.assertIn("ensure_header_texture", patch_text)
        self.assertIn("resolve_corner_radius", patch_text)
        self.assertIn("read_pixdecor_option", patch_text)
        self.assertIn("rounded_corner_radius", patch_text)
        self.assertIn("get_close_button_view_at", patch_text)
        self.assertIn("scale_backdrop_node_t", patch_text)
        self.assertIn("lock_live_toplevel", patch_text)
        self.assertIn("std::weak_ptr<wf::view_interface_t> last_title_overlay", patch_text)
        self.assertIn("ov->detach();", patch_text)
        self.assertIn("view->disconnect(&view_geometry_changed);", patch_text)
        # Scale adds +1 to root_node's enabled refcount for was_minimized views and must always
        # release that ref unconditionally on cleanup, even if the view was unminimized in Scale.
        self.assertNotIn("e.second.was_minimized && e.first->minimized", patch_text)
        self.assertNotIn("scale_data.at(view).was_minimized && view->minimized", patch_text)
        # Skip empty-damage render instructions on scale title/ring overlays.
        self.assertIn("auto our_damage = damage & bbox;", patch_text)
        self.assertIn("if (our_damage.empty())", patch_text)

        # Layout queues a redraw. Only the frame hook should advance moving views.
        patched = "\n".join(line[1:] for line in patch_text.splitlines() if line.startswith(("+", " ")))
        layout = patched.split("void apply_planned_slots(", 1)[1].split("void layout_workspace(", 1)[0]
        self.assertIn("output->render->schedule_redraw();", layout)
        self.assertNotIn("transform_views();", layout)
        self.assertEqual(patched.count("progress = motion.progress()"), 1)
        for axis in ("scale_x", "scale_y", "translation_x", "translation_y"):
            self.assertIn(f"->{axis} = sample(motion.{axis});", patched)

        # Workspace schematic selector defaults to bottom_right and supports all 8 corner/edge anchors.
        self.assertIn('name="workspace_selector_position"', patch_text)
        self.assertIn("<default>bottom_right</default>", patch_text)
        self.assertIn("parse_selector_position", patch_text)
        for pos in (
            "top_left",
            "top",
            "top_right",
            "left",
            "right",
            "bottom_left",
            "bottom",
            "bottom_right",
        ):
            self.assertIn(f"<value>{pos}</value>", patch_text)

    def test_kanso_settings_exposes_scale_workspace_selector_position_selector(self) -> None:
        core_src = (
            REPO_ROOT
            / "apps"
            / "kanso-settings"
            / "crates"
            / "kanso-settings-core"
            / "src"
            / "workspaces.rs"
        ).read_text(encoding="utf-8")
        ui_src = (
            REPO_ROOT
            / "apps"
            / "kanso-settings"
            / "crates"
            / "kanso-settings-ui"
            / "src"
            / "pages"
            / "workspaces.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("enum ScaleWorkspaceSelectorPosition", core_src)
        self.assertIn("workspace_selector_position", core_src)
        for pos in (
            "top_left",
            "top",
            "top_right",
            "left",
            "right",
            "bottom_left",
            "bottom",
            "bottom_right",
        ):
            self.assertIn(f'"{pos}"', core_src)
        self.assertIn("Workspace Selector Position", ui_src)
        self.assertIn("ScaleWorkspaceSelectorPosition::ALL", ui_src)

    def test_wayfire_pkgbuild_wires_gles2_downscale_filter_for_scale_and_expo(self) -> None:
        patch_path = REPO_ROOT / "packages" / "wayfire" / "gles2-downscale-filter.patch"
        pkgbuild_text = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(
            encoding="utf-8"
        )
        self.assertTrue(
            patch_path.is_file(), "packages/wayfire/gles2-downscale-filter.patch is missing"
        )
        digest = hashlib.blake2b(patch_path.read_bytes()).hexdigest()
        self.assertIn("'gles2-downscale-filter.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/gles2-downscale-filter.patch"', pkgbuild_text)

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("downscale_fragment_shader_source", patch_text)
        self.assertIn("render_downscaled_texture", patch_text)
        self.assertIn("src/view/view-3d.cpp", patch_text)
        self.assertIn("plugins/common/workspace-wall.cpp", patch_text)
        render = patch_text.split("+++ b/src/view/view-3d.cpp", 1)[1]
        additions = "\n".join(line[1:] for line in render.splitlines() if line.startswith("+"))
        before_texture = additions.split("this->get_texture(", 1)[0]
        self.assertRegex(before_texture, r"if \(data\.damage\.empty\(\)\)\s*\{\s*return;")
        self.assertRegex(before_texture, r"if \(self->get_alpha\(\) <= 1e-4f\)\s*\{\s*return;")

    def test_theme_toggle_syncs_scale_colors_and_custom_accent(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            cfg = home / ".config"
            (cfg / "kanso").mkdir(parents=True)
            (cfg / "kanso" / "theme-state").write_text("dark\n", encoding="utf-8")
            (cfg / "kanso" / "tokens-dark.css").write_text(
                "@define-color kanso_bg rgba(22, 22, 22, 0.50);\n"
                "@define-color kanso_accent #3b82f6;\n",
                encoding="utf-8",
            )
            (cfg / "kanso" / "tokens-light.css").write_text(
                "@define-color kanso_bg rgba(246, 246, 246, 0.82);\n"
                "@define-color kanso_accent #1d4ed8;\n",
                encoding="utf-8",
            )
            wf_ini = cfg / "wayfire.ini"
            wf_ini.write_text(
                (REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini").read_text(
                    encoding="utf-8"
                ),
                encoding="utf-8",
            )

            proc_light = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_light.returncode, 0, proc_light.stderr)
            light_wf = wf_ini.read_text(encoding="utf-8")
            # Light surface_opacity 0.82 -> Scale bg alpha = 0.89 + 0.08 * 0.82 = 0.956
            self.assertIn("bg_color = 0.965 0.965 0.965 0.956", light_wf)
            self.assertIn("text_color = 0.094 0.094 0.094 0.920", light_wf)
            # #1d4ed8 -> 0.114 0.306 0.847 0.850
            self.assertIn("highlight_color = 0.114 0.306 0.847 0.850", light_wf)

            proc_dark = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_dark.returncode, 0, proc_dark.stderr)
            dark_wf = wf_ini.read_text(encoding="utf-8")
            self.assertIn("bg_color = 0.086 0.086 0.086 0.900", dark_wf)
            self.assertIn("text_color = 0.950 0.950 0.950 0.920", dark_wf)
            # #3b82f6 -> 0.231 0.510 0.965 0.850
            self.assertIn("highlight_color = 0.231 0.510 0.965 0.850", dark_wf)


if __name__ == "__main__":
    unittest.main()
