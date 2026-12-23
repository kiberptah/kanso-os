#!/usr/bin/env python3
"""Headless unit tests for configs/bin/kanso-theme-toggle (Stage 2 exit gate)."""

from __future__ import annotations

import configparser
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SKEL_DIR = REPO_ROOT / "configs" / "skel"
THEME_CLI = REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle"


def _resolve_settings_bin() -> str | None:
    override = os.environ.get("KANSO_SETTINGS_BIN", "").strip()
    if override and Path(override).is_file() and os.access(override, os.X_OK):
        return override
    for cand in (
        REPO_ROOT / "apps" / "kanso-settings" / "target" / "debug" / "kanso-settings",
        REPO_ROOT / "apps" / "kanso-settings" / "target" / "release" / "kanso-settings",
        Path("/usr/bin/kanso-settings"),
    ):
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
    return None


def _theme_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    env = dict(os.environ)
    bin_path = _resolve_settings_bin()
    if bin_path:
        env["KANSO_SETTINGS_BIN"] = bin_path
    if extra:
        env.update(extra)
    return env


class TestKansoThemeToggle(unittest.TestCase):
    def _make_fake_home(self, tmp: str) -> Path:
        home = Path(tmp) / "home"
        shutil.copytree(SKEL_DIR, home)
        return home

    def test_dry_run_makes_zero_mutations(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            before_state = (home / ".config" / "kanso" / "theme-state").read_text(encoding="utf-8")
            before_wf = (home / ".config" / "wayfire.ini").read_text(encoding="utf-8")

            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--dry-run", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("[DRY-RUN]", proc.stdout)
            self.assertIn("dark -> light (dry-run)", proc.stdout)
            self.assertEqual((home / ".config" / "kanso" / "theme-state").read_text(encoding="utf-8"), before_state)
            self.assertEqual((home / ".config" / "wayfire.ini").read_text(encoding="utf-8"), before_wf)

    def test_atomic_dark_light_dark_roundtrip(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"
            before_parser = configparser.ConfigParser(interpolation=None, strict=False)
            before_parser.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            before_fade_enabled_for = before_parser["animate"]["fade_enabled_for"]

            # Toggle dark -> light
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "light")
            self.assertIn("tokens-light.css", (cfg / "kanso" / "tokens.css").read_text(encoding="utf-8"))
            self.assertIn("gtk-theme-name=Kanso-b\n", (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn(
                "gtk-application-prefer-dark-theme=0\n",
                (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"),
            )
            self.assertIn("gtk-icon-theme-name=Kanso-Light", (cfg / "gtk-4.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn("theme=KansoAcrylicLight", (cfg / "Kvantum" / "kvantum.kvconfig").read_text(encoding="utf-8"))
            self.assertIn("icon_theme=Kanso-Light", (cfg / "qt6ct" / "qt6ct.conf").read_text(encoding="utf-8"))
            self.assertIn("theme-light.ini", (cfg / "foot" / "theme.ini").read_text(encoding="utf-8"))
            self.assertIn("kanso-light.png", (cfg / "hypr" / "hyprlock.conf").read_text(encoding="utf-8"))

            # Verify wayfire.ini remains valid INI and preserves keybindings with Light v2 material baseline
            wf_text = (cfg / "wayfire.ini").read_text(encoding="utf-8")
            parser = configparser.ConfigParser(interpolation=None, strict=False)
            parser.read_string(wf_text)
            self.assertEqual(parser["blur"]["tint_color"], "1.000 1.000 1.000 1.000")
            self.assertEqual(parser["blur"]["tint_alpha"], "0.06")
            self.assertEqual(parser["blur"]["opaque_background_color"], "0.965 0.965 0.965 1.000")
            self.assertEqual(parser["blur"]["noise_strength"], "0.015")
            self.assertEqual(parser["blur"]["vibrancy"], "0.12")
            self.assertEqual(parser["blur"]["contrast"], "0.96")
            self.assertEqual(parser["pixdecor"]["button_layout"], ":minimize,maximize,close")
            # Premultiplied rgba(246, 246, 246, 0.82) = (0.791, 0.791, 0.791, 0.820)
            self.assertEqual(parser["pixdecor"]["fg_color"], "0.791 0.791 0.791 0.820")
            self.assertEqual(parser["pixdecor"]["bg_color"], "0.791 0.791 0.791 0.820")
            self.assertEqual(parser["pixdecor"]["fg_text_color"], "0.094 0.094 0.094 0.920")
            self.assertEqual(parser["pixdecor"]["bg_text_color"], "0.282 0.282 0.282 0.800")
            self.assertEqual(parser["core"]["background_color"], "0.0 0.0 0.0 1.0")
            self.assertEqual(parser["animate"]["open_animation"], "zoom")
            self.assertEqual(parser["animate"]["close_animation"], "zoom")
            self.assertEqual(parser["animate"]["minimize_animation"], "zoom")
            self.assertEqual(parser["animate"]["fade_enabled_for"], before_fade_enabled_for)
            self.assertEqual(parser["command"]["binding_launcher"], "<super>")
            self.assertEqual(parser["command"]["command_launcher"], "kanso-launcher toggle")
            self.assertEqual(parser["command"]["binding_switcher_next"], "<alt> KEY_TAB")
            self.assertEqual(parser["command"]["command_switcher_next"], "kanso-switcher next")
            self.assertEqual(parser["command"]["binding_switcher_prev"], "<alt> <shift> KEY_TAB")
            self.assertEqual(parser["command"]["command_switcher_prev"], "kanso-switcher prev")
            self.assertNotIn("fast-switcher", parser["core"]["plugins"].split())
            self.assertFalse(parser.has_section("fast-switcher"))
            self.assertEqual(parser["command"]["binding_screenshot_full"], "KEY_SYSRQ | KEY_PRINT")
            self.assertEqual(
                parser["command"]["binding_screenshot_region"],
                "<ctrl> KEY_SYSRQ | <ctrl> KEY_PRINT",
            )
            self.assertNotIn("release_binding_launcher", parser["command"])
            self.assertEqual(parser["command"]["command_files"], "thunar")

            # Toggle back light -> dark (implicit toggle)
            proc2 = subprocess.run(
                [sys.executable, str(THEME_CLI), "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc2.returncode, 0, proc2.stderr)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "dark")
            self.assertIn("tokens-dark.css", (cfg / "kanso" / "tokens.css").read_text(encoding="utf-8"))
            self.assertIn("gtk-theme-name=Kanso-a-dark\n", (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn(
                "gtk-application-prefer-dark-theme=0\n",
                (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"),
            )
            self.assertIn("gtk-icon-theme-name=Kanso-Dark", (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"))
            self.assertIn("theme=KansoAcrylicDark", (cfg / "Kvantum" / "kvantum.kvconfig").read_text(encoding="utf-8"))
            wf_dark_parser = configparser.ConfigParser(interpolation=None, strict=False)
            wf_dark_parser.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(wf_dark_parser["blur"]["tint_color"], "0.000 0.000 0.000 1.000")
            self.assertEqual(wf_dark_parser["blur"]["tint_alpha"], "0.00")
            self.assertEqual(
                wf_dark_parser["blur"]["opaque_background_color"],
                "0.086 0.086 0.086 1.000",
            )
            self.assertEqual(wf_dark_parser["blur"]["noise_strength"], "0.020")
            self.assertEqual(wf_dark_parser["pixdecor"]["fg_color"], "0.043 0.043 0.043 0.500")
            self.assertEqual(wf_dark_parser["pixdecor"]["bg_color"], "0.043 0.043 0.043 0.500")
            self.assertEqual(wf_dark_parser["pixdecor"]["fg_text_color"], "0.950 0.950 0.950 0.600")
            self.assertEqual(wf_dark_parser["pixdecor"]["bg_text_color"], "0.640 0.640 0.640 0.600")

    def test_header_colors_match_acrylic_body_seamlessly(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
        # Premultiplied rgba(22, 22, 22, 0.50) = (0.043, 0.043, 0.043, 0.500)
        self.assertEqual(wf_parser["pixdecor"]["fg_color"], "0.043 0.043 0.043 0.500")
        self.assertEqual(wf_parser["pixdecor"]["bg_color"], "0.043 0.043 0.043 0.500")

        for gtk_css_rel in (".config/kanso/gtk-3.0.css", ".config/kanso/gtk-4.0.css"):
            css = (SKEL_DIR / gtk_css_rel).read_text(encoding="utf-8")
            self.assertIn("headerbar,", css)
            self.assertIn("background-color: transparent;", css)
            self.assertIn("background-image: none;", css)
            self.assertIn("border-bottom: none;", css)
            self.assertIn("box-shadow: none;", css)

        # GTK3 gtk_window_draw does not paint window.background behind top-level CSD .titlebar
        # (e.g. XfceTitledDialog / Thunar Preferences); painting @kanso_bg on direct CSD
        # .titlebar children keeps Wayfire Acrylic blur & tint active without double-alpha.
        gtk3_css = (SKEL_DIR / ".config" / "kanso" / "gtk-3.0.css").read_text(encoding="utf-8")
        self.assertIn(
            "window.csd:not(.popup):not(.tooltip):not(.menu) > .titlebar,",
            gtk3_css,
        )
        self.assertIn(
            "dialog.csd:not(.popup):not(.tooltip):not(.menu) > .titlebar,",
            gtk3_css,
        )
        self.assertIn("notebook > stack:not(:only-child),", gtk3_css)

        # Custom surface opacity in tokens-dark.css is preserved in premultiplied pixdecor colors
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            tokens_dark = home / ".config" / "kanso" / "tokens-dark.css"
            tokens_dark.write_text(
                tokens_dark.read_text(encoding="utf-8").replace(
                    "rgba(22, 22, 22, 0.50)", "rgba(22, 22, 22, 0.80)"
                ),
                encoding="utf-8",
            )
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            p = configparser.ConfigParser(interpolation=None, strict=False)
            p.read_string((home / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p["pixdecor"]["fg_color"], "0.069 0.069 0.069 0.800")
            self.assertEqual(p["pixdecor"]["bg_color"], "0.069 0.069 0.069 0.800")

        # pixdecor must apply no-client-overlap.patch to prevent 1px double-composited header seams
        pix_pkgbuild = (REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD").read_text(encoding="utf-8")
        pix_patch = (REPO_ROOT / "packages" / "pixdecor" / "no-client-overlap.patch").read_text(encoding="utf-8")
        self.assertIn("no-client-overlap.patch", pix_pkgbuild)
        self.assertIn("clip_cached_region_to_frame", pix_patch)
        self.assertIn("-            theme.get_title_height() + (maximized ? 0 : border / 2 + 1),", pix_patch)

    def test_flush_corner_clipped_pixdecor_and_csd_negotiation_defaults(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))

        # Apps that insist on CLIENT_SIDE (Firefox, Electron/Chromium, Telegram, GTK HeaderBar)
        # must keep their own header while protocol-compliant SSD apps use pixdecor.
        self.assertEqual(wf_parser["core"]["preferred_decoration_mode"], "server")
        self.assertEqual(wf_parser["workarounds"]["force_preferred_decoration_mode"], "false")
        self.assertEqual(wf_parser["pixdecor"]["always_decorate"], "none")

        # Flush Corner-Clipped (Fitts's Law) taller header & zero-gap button defaults
        self.assertEqual(wf_parser["pixdecor"]["title_height"], "38")
        self.assertEqual(wf_parser["pixdecor"]["button_width"], "46")
        self.assertEqual(wf_parser["pixdecor"]["left_button_spacing"], "0")
        self.assertEqual(wf_parser["pixdecor"]["right_button_spacing"], "0")

        pix_pkgbuild = (REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD").read_text(encoding="utf-8")
        flush_patch = (REPO_ROOT / "packages" / "pixdecor" / "flush-corner-buttons.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("flush-corner-buttons.patch", pix_pkgbuild)
        self.assertIn("get_visible_header_height", flush_patch)
        self.assertIn("is_outside_top_rounded_corner", flush_patch)
        self.assertIn("icon_offset_x", flush_patch)
        self.assertIn("cairo_rectangle(cr, 0.0, 0.0,", flush_patch)

        bevel_clip_patch = (REPO_ROOT / "packages" / "pixdecor" / "flush-buttons-bevel-clip.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("flush-buttons-bevel-clip.patch", pix_pkgbuild)
        self.assertIn("compute_header_frame_insets", bevel_clip_patch)
        self.assertIn("trace_flush_button_hover_path", bevel_clip_patch)
        self.assertIn("BUTTON_CORNER_RIGHT", bevel_clip_patch)

    def test_top_light_bevel_across_pixdecor_tokens_and_gtk_csd(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
        self.assertEqual(wf_parser["pixdecor"]["top_bevel_width"], "2.0")
        self.assertEqual(wf_parser["pixdecor"]["top_bevel_color"], "1.000 1.000 1.000 0.150")
        self.assertEqual(wf_parser["pixdecor"]["inactive_top_bevel_color"], "1.000 1.000 1.000 0.067")

        pix_pkgbuild = (REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD").read_text(encoding="utf-8")
        bevel_patch = (REPO_ROOT / "packages" / "pixdecor" / "top-light-bevel.patch").read_text(encoding="utf-8")
        self.assertIn("top-light-bevel.patch", pix_pkgbuild)
        self.assertIn("top_bevel_width", bevel_patch)
        self.assertIn("top_bevel_color", bevel_patch)
        self.assertIn("inactive_top_bevel_color", bevel_patch)
        self.assertIn("float bevel_mask = max(0.0, in_pad - in_shifted);", bevel_patch)

        tokens_dark = (SKEL_DIR / ".config" / "kanso" / "tokens-dark.css").read_text(encoding="utf-8")
        tokens_light = (SKEL_DIR / ".config" / "kanso" / "tokens-light.css").read_text(encoding="utf-8")
        self.assertIn("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);", tokens_dark)
        self.assertIn("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.07);", tokens_dark)
        self.assertIn("@define-color kanso_top_bevel          rgba(255, 255, 255, 0.78);", tokens_light)
        self.assertIn("@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.42);", tokens_light)

        for gtk_css_rel in (".config/kanso/gtk-3.0.css", ".config/kanso/gtk-4.0.css"):
            css = (SKEL_DIR / gtk_css_rel).read_text(encoding="utf-8")
            self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel;", css)
            self.assertIn("box-shadow: inset 0 2px 0 @kanso_top_bevel_inactive;", css)

        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"

            proc_light = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_light.returncode, 0, proc_light.stderr)
            p_light = configparser.ConfigParser(interpolation=None, strict=False)
            p_light.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_light["pixdecor"]["top_bevel_color"], "1.000 1.000 1.000 0.780")
            self.assertEqual(p_light["pixdecor"]["inactive_top_bevel_color"], "1.000 1.000 1.000 0.420")

            proc_dark = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_dark.returncode, 0, proc_dark.stderr)
            p_dark = configparser.ConfigParser(interpolation=None, strict=False)
            p_dark.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_dark["pixdecor"]["top_bevel_color"], "1.000 1.000 1.000 0.150")
            self.assertEqual(p_dark["pixdecor"]["inactive_top_bevel_color"], "1.000 1.000 1.000 0.067")

    def test_gtk3_thunar_translucent_highlight_rules(self) -> None:
        gtk3_css = (SKEL_DIR / ".config" / "kanso" / "gtk-3.0.css").read_text(encoding="utf-8")
        # Inner Thunar views & chrome must be transparent so Acrylic glass shows through
        for selector in (
            ".thunar .standard-view .view",
            ".thunar .sidebar .view",
            ".thunar .shortcuts-pane .view",
            ".thunar .location-bar",
            ".thunar .standard-view treeview.view header button",
            ".thunar notebook > stack",
            ".thunar scrollbar",
        ):
            self.assertIn(selector, gtk3_css)

        # Hover & selection highlighters must use per-mode semantic @kanso_thunar_* tokens (zero inline alpha stacking)
        self.assertIn(".thunar .standard-view treeview.view:not(:selected):hover", gtk3_css)
        self.assertIn("background-color: @kanso_thunar_hover_bg;", gtk3_css)
        self.assertIn(".thunar .standard-view .view:selected", gtk3_css)
        self.assertIn("background-color: @kanso_thunar_selected_bg;", gtk3_css)
        self.assertIn("background-image: image(@kanso_thunar_selected_bg);", gtk3_css)
        self.assertIn("background-image: image(@kanso_thunar_selected_hover_bg);", gtk3_css)
        self.assertIn("color: @kanso_fg;", gtk3_css)
        self.assertNotIn("@define-color kanso_thunar_", gtk3_css)

        # Per-mode translucent Thunar tokens live in generated tokens-dark.css & tokens-light.css
        for tok_name in ("tokens-dark.css", "tokens-light.css"):
            tok_text = (SKEL_DIR / ".config" / "kanso" / tok_name).read_text(encoding="utf-8")
            for sym in (
                "kanso_thunar_selected_bg",
                "kanso_thunar_selected_hover_bg",
                "kanso_thunar_selected_bg_backdrop",
                "kanso_thunar_hover_bg",
                "kanso_thunar_hover_bg_backdrop",
                "kanso_thunar_highlight_alpha",
                "kanso_thunar_highlight_alpha_backdrop",
            ):
                self.assertIn(f"@define-color {sym}", tok_text, f"{tok_name} missing {sym}")

        # Row spacing & 1px transparent gap between adjacent hover/selection highlights
        self.assertIn("-GtkTreeView-vertical-separator: 3;", gtk3_css)
        self.assertIn(".thunar .standard-view treeview.view:selected:not(:drop(active))", gtk3_css)
        self.assertIn(".thunar .shortcuts-pane treeview.view:hover:not(:drop(active))", gtk3_css)
        self.assertIn("border-bottom: 1px solid transparent;", gtk3_css)
        self.assertIn("background-clip: padding-box;", gtk3_css)
        # Thunar Places/Tree sidebar and file view omit their top horizontal border in both 1-tab and multi-tab panes
        self.assertIn(".thunar .shortcuts-pane:backdrop {", gtk3_css)
        self.assertIn("border-top-width: 0;", gtk3_css)
        self.assertIn(".thunar .standard-view:not(:drop(active)),", gtk3_css)
        self.assertIn(".thunar .standard-view:backdrop:not(:drop(active)) {", gtk3_css)
        # Global GTK3 dialog tabs keep Kanso UI flat-tint + 2px accent-underline style
        self.assertIn("notebook > header.top {", gtk3_css)
        self.assertIn("border-radius: 10px 10px 0 0;", gtk3_css)
        self.assertIn("background-color: @kanso_accent_subtle;", gtk3_css)
        self.assertIn("box-shadow: inset 0 -2px @kanso_accent;", gtk3_css)
        # Thunar pane tabs use the accented segmented style inside a shallow recessed track
        self.assertIn(".thunar scrolledwindow.kanso-pane-tab-scroll {", gtk3_css)
        self.assertIn(".thunar notebook > header > tabs > tab,", gtk3_css)
        self.assertIn("min-height: 26px;", gtk3_css)
        self.assertIn("border-radius: 6px;", gtk3_css)
        self.assertIn(".thunar .kanso-pane-tab.active {\n    background-color: @kanso_accent;", gtk3_css)
        self.assertIn(
            "box-shadow: inset 0 1px @kanso_top_bevel, 0 1px 2px @kanso_tab_shadow;",
            gtk3_css,
        )
        self.assertIn(
            "@define-color kanso_tab_shadow alpha(@kanso_shadow, 0.50);",
            (SKEL_DIR / ".config/kanso/thunar-tokens.css").read_text(),
        )
        self.assertIn(
            '@import url("thunar-tokens.css");',
            gtk3_css,
        )
        self.assertIn(".thunar notebook > header > tabs > tab button.flat {", gtk3_css)
        # Thunar edited path / toolbar entry matches Kanso UI recessed .ku-entry text field style
        self.assertIn(".thunar toolbar entry,", gtk3_css)
        self.assertIn(".thunar toolbar entry:focus,", gtk3_css)
        self.assertIn("background-color: @kanso_bg_recessed;", gtk3_css)
        self.assertIn("box-shadow: inset 0 2px 3px @kanso_field_shadow, inset 0 -1px @kanso_top_bevel;", gtk3_css)
        self.assertIn(".thunar toolbar entry selection,", gtk3_css)
        # Thunar breadcrumb pathbar (button mode) matches Kanso UI Soft satin segmented style
        self.assertIn(".thunar .path-bar,\n.thunar .path-bar.linked {", gtk3_css)
        self.assertIn(".thunar .path-bar.linked > button.location-button:checked,", gtk3_css)
        self.assertIn(".thunar .path-bar.linked > button.location-button:drop(active) {", gtk3_css)

        # Patched Thunar keeps per-folder highlight colors enabled while obeying the 1px CSS gap and translucent selection
        thunar_xml = (SKEL_DIR / ".config" / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml").read_text(
            encoding="utf-8"
        )
        self.assertIn('name="misc-highlighting-enabled" type="bool" value="true"', thunar_xml)
        patch_path = REPO_ROOT / "packages" / "thunar" / "row-highlight-spacing.patch"
        self.assertTrue(patch_path.is_file())
        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("kanso_thunar_highlight_alpha", patch_text)
        self.assertIn("kanso_thunar_highlight_alpha_backdrop", patch_text)
        self.assertIn("thunar_window_queue_redraw", patch_text)
        self.assertIn("kanso-is-name-renderer", patch_text)
        self.assertIn("cairo_pattern_create_linear", patch_text)
        self.assertIn("kanso_thunar_hover_bg", patch_text)
        self.assertIn("PANGO_WEIGHT_BOLD", patch_text)

    def test_default_thunar_settings(self) -> None:
        thunar_xml = SKEL_DIR / ".config" / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml"
        root = ET.fromstring(thunar_xml.read_text(encoding="utf-8"))
        self.assertEqual(root.tag, "channel")
        self.assertEqual(root.attrib.get("name"), "thunar")

        props = {el.attrib["name"]: (el.attrib["type"], el.attrib["value"]) for el in root.findall("property")}
        expected = {
            "last-view": ("string", "ThunarDetailsView"),
            "last-icon-view-zoom-level": ("string", "THUNAR_ZOOM_LEVEL_100_PERCENT"),
            "last-details-view-zoom-level": ("string", "THUNAR_ZOOM_LEVEL_38_PERCENT"),
            "last-window-width": ("int", "917"),
            "last-window-height": ("int", "741"),
            "last-window-maximized": ("bool", "false"),
            "last-separator-position": ("int", "179"),
            "last-location-bar": ("string", "ThunarLocationButtons"),
            "last-toolbar-items": (
                "string",
                "menu:0,open-home:1,back:1,forward:1,open-parent:0,new-tab:0,new-window:0,"
                "toggle-split-view:0,undo:0,redo:0,zoom-out:0,zoom-in:0,zoom-reset:0,"
                "view-as-icons:0,view-as-detailed-list:0,view-as-compact-list:0,view-switcher:0,"
                "location-bar:1,reload:0,search:1,image-preview:1",
            ),
            "last-sort-column": ("string", "THUNAR_COLUMN_NAME"),
            "last-sort-order": ("string", "GTK_SORT_ASCENDING"),
            "last-image-preview-visible": ("bool", "true"),
            "last-side-pane": ("string", "THUNAR_SIDEPANE_TYPE_SHORTCUTS"),
            "last-statusbar-visible": ("bool", "true"),
            "last-menubar-visible": ("bool", "false"),
            "misc-symbolic-icons-in-toolbar": ("bool", "true"),
            "misc-symbolic-icons-in-sidepane": ("bool", "false"),
            "misc-highlighting-enabled": ("bool", "true"),
            "misc-expandable-folders": ("bool", "true"),
            "misc-single-click": ("bool", "false"),
            "misc-middle-click-in-tab": ("bool", "true"),
            "misc-image-preview-mode": ("string", "THUNAR_IMAGE_PREVIEW_MODE_EMBEDDED"),
        }
        for key, val in expected.items():
            self.assertEqual(props.get(key), val, f"Unexpected Thunar default for {key}")

    def test_systemic_icon_wrapper_defaults_and_build(self) -> None:
        icons_src = REPO_ROOT / "configs" / "icons"
        manifest = tomllib.loads((icons_src / "theme.toml").read_text(encoding="utf-8"))
        dark_name = manifest["modes"]["dark"]["name"]
        light_name = manifest["modes"]["light"]["name"]
        self.assertEqual(dark_name, "Kanso-Dark")
        self.assertEqual(light_name, "Kanso-Light")

        self.assertIn(
            f"gtk-icon-theme-name={dark_name}",
            (SKEL_DIR / ".config" / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8"),
        )
        self.assertIn(
            f"gtk-icon-theme-name={dark_name}",
            (SKEL_DIR / ".config" / "gtk-4.0" / "settings.ini").read_text(encoding="utf-8"),
        )
        self.assertIn(
            f"icon_theme={dark_name}",
            (SKEL_DIR / ".config" / "qt5ct" / "qt5ct.conf").read_text(encoding="utf-8"),
        )
        self.assertIn(
            f"icon_theme={dark_name}",
            (SKEL_DIR / ".config" / "qt6ct" / "qt6ct.conf").read_text(encoding="utf-8"),
        )
        self.assertIn(
            f'icon_theme_name = "{dark_name}"',
            (REPO_ROOT / "configs" / "etc" / "greetd" / "kanso-regreet.toml").read_text(encoding="utf-8"),
        )

        thunar_xml = SKEL_DIR / ".config" / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml"
        self.assertIn(
            'name="misc-symbolic-icons-in-toolbar" type="bool" value="true"',
            thunar_xml.read_text(encoding="utf-8"),
        )
        self.assertIn(
            'name="misc-symbolic-icons-in-sidepane" type="bool" value="false"',
            thunar_xml.read_text(encoding="utf-8"),
        )

        # Materialize both wrapper themes from configs/icons/theme.toml into a temp dir and validate output
        builder = icons_src / "build-themes.py"
        symbolic_src = manifest["meta"]["symbolic_source_dir"]
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            proc = subprocess.run(
                [sys.executable, str(builder), str(icons_src), str(out_dir)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            for mode_key in ("dark", "light"):
                mode_cfg = manifest["modes"][mode_key]
                theme_name = mode_cfg["name"]
                expected_inherits = ",".join(mode_cfg["inherits"])
                theme_dir = out_dir / theme_name
                index_file = theme_dir / "index.theme"
                self.assertTrue(index_file.is_file(), f"Missing {index_file}")
                parser = configparser.ConfigParser(interpolation=None, strict=False)
                parser.read_string(index_file.read_text(encoding="utf-8"))
                self.assertEqual(parser["Icon Theme"]["Name"], theme_name)
                self.assertEqual(parser["Icon Theme"]["Inherits"], expected_inherits)

                # Verify symbolic alias symlinks point into the backing pack's native monochrome SVGs
                for rel_svg, expected_target in (
                    (
                        "symbolic/categories/applications-accessories-symbolic.svg",
                        f"../../../{symbolic_src}/16x16/symbolic/categories/applications-utilities-symbolic.svg",
                    ),
                    (
                        "symbolic/apps/preferences-desktop-multitasking-symbolic.svg",
                        f"../../../{symbolic_src}/16x16/symbolic/actions/view-dual-symbolic.svg",
                    ),
                    (
                        "symbolic/apps/preferences-desktop-theme-symbolic.svg",
                        f"../../../{symbolic_src}/16x16/symbolic/apps/preferences-desktop-appearance-symbolic.svg",
                    ),
                    (
                        "symbolic/status/kanso-notifications-symbolic.svg",
                        f"../../../{symbolic_src}/16x16/symbolic/status/user-available-symbolic.svg",
                    ),
                    (
                        "symbolic/status/kanso-notifications-disabled-symbolic.svg",
                        f"../../../{symbolic_src}/16x16/symbolic/status/notifications-disabled-symbolic.svg",
                    ),
                ):
                    p = theme_dir / rel_svg
                    self.assertTrue(p.is_symlink(), f"Missing alias symlink: {p}")
                    self.assertEqual(str(p.readlink()), expected_target)

                # Ensure no panel icons are overridden in the wrapper
                self.assertFalse((theme_dir / "scalable" / "places" / "folder.svg").exists())
                self.assertFalse((theme_dir / "panel").exists())

                # Verify default neutral-gray Papirus folder icons (never blue) across sizes 22..64
                for sz in (22, 24, 32, 48, 64):
                    self.assertIn(f"{sz}x{sz}/places", parser["Icon Theme"]["Directories"])
                    self.assertIn(f"{sz}x{sz}@2x/places", parser["Icon Theme"]["Directories"])
                    for generic, expected_grey in (
                        ("folder.svg", "folder-grey.svg"),
                        ("user-home.svg", "user-grey-home.svg"),
                        ("folder-download.svg", "folder-grey-download.svg"),
                        ("user-desktop.svg", "user-grey-desktop.svg"),
                    ):
                        flink = theme_dir / f"{sz}x{sz}" / "places" / generic
                        self.assertTrue(flink.is_symlink(), f"Missing gray folder symlink: {flink}")
                        self.assertEqual(
                            str(flink.readlink()),
                            f"../../../{symbolic_src}/{sz}x{sz}/places/{expected_grey}",
                        )
                    inode = theme_dir / f"{sz}x{sz}" / "places" / "inode-directory.svg"
                    self.assertTrue(inode.is_symlink(), f"Missing chained alias: {inode}")
                    self.assertEqual(str(inode.readlink()), "folder.svg")

                # Verify redesigned Papirus-compliant file manager icon across all 6 sizes & @2x
                for sz in (16, 22, 24, 32, 48, 64):
                    self.assertIn(f"{sz}x{sz}/apps", parser["Icon Theme"]["Directories"])
                    self.assertIn(f"{sz}x{sz}@2x/apps", parser["Icon Theme"]["Directories"])
                    fm_svg = theme_dir / f"{sz}x{sz}" / "apps" / "system-file-manager.svg"
                    self.assertTrue(fm_svg.is_file(), f"Missing {fm_svg}")
                    svg_text = fm_svg.read_text(encoding="utf-8")
                    self.assertNotIn("Gradient", svg_text)
                    self.assertNotIn("clipPath", svg_text)
                    for hex_color in ("#6e6e6e", "#969696", "#5294e2", "#79d456", "#fecd38"):
                        self.assertIn(hex_color, svg_text)
                    for alias in ("org.xfce.thunar", "org.xfce.filemanager", "thunar", "file-manager"):
                        alias_path = theme_dir / f"{sz}x{sz}" / "apps" / f"{alias}.svg"
                        self.assertTrue(alias_path.is_file(), f"Missing or broken alias: {alias_path}")
                    hi_dpi_path = theme_dir / f"{sz}x{sz}@2x" / "apps" / "org.xfce.thunar.svg"
                    self.assertTrue(hi_dpi_path.is_file(), f"Missing or broken @2x icon: {hi_dpi_path}")

                # Verify colored Papirus drive-harddisk device override (unshadowed from panel/)
                for sz in (22, 24):
                    self.assertIn(f"{sz}x{sz}/devices", parser["Icon Theme"]["Directories"])
                    self.assertIn(f"{sz}x{sz}@2x/devices", parser["Icon Theme"]["Directories"])
                    dev_link = theme_dir / f"{sz}x{sz}" / "devices" / "drive-harddisk.svg"
                    self.assertTrue(dev_link.is_symlink(), f"Missing device override symlink: {dev_link}")
                    self.assertEqual(
                        str(dev_link.readlink()),
                        f"../../../{symbolic_src}/{sz}x{sz}/devices/drive-harddisk.svg",
                    )

    def test_maximized_rounded_corners_across_pixdecor_and_wayfire_blur(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
        self.assertEqual(wf_parser["pixdecor"]["overlay_engine"], "rounded_corners")
        self.assertEqual(wf_parser["pixdecor"]["maximized_rounded_corners"], "true")

        pix_pkgbuild = (REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD").read_text(encoding="utf-8")
        max_rc_patch = (
            REPO_ROOT / "packages" / "pixdecor" / "maximized-rounded-corners.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("maximized-rounded-corners.patch", pix_pkgbuild)
        self.assertIn('<option name="maximized_rounded_corners" type="bool">', max_rc_patch)
        self.assertIn("sync_rounded_corners_transformer", max_rc_patch)
        self.assertIn("theme_maximized_rounded_corners", max_rc_patch)

        blur_patch = (REPO_ROOT / "packages" / "wayfire" / "acrylic-kawase.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("pixdecor/maximized_rounded_corners", blur_patch)
        self.assertIn("pixdecor_rounded_corners", blur_patch)
        self.assertIn("const bool round_corners = is_rounded_corners && (!is_tiled || max_rc);", blur_patch)

        csd_outline_patch = (
            REPO_ROOT / "packages" / "pixdecor" / "csd-corners-and-maximized-outline.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("csd-corners-and-maximized-outline.patch", pix_pkgbuild)
        self.assertIn("keep_maximized_outline", csd_outline_patch)
        self.assertIn("csd_needs_rc", csd_outline_patch)
        self.assertIn("on_view_activated", csd_outline_patch)

    def test_preserves_custom_wallpaper_and_blur_tuning_and_gates_live_cmds_by_home(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"

            # Set a custom user wallpaper in hyprlock.conf
            hypr_conf = cfg / "hypr" / "hyprlock.conf"
            custom_wall = "/home/custom/Pictures/my-wallpaper.png"
            hypr_conf.write_text(
                hypr_conf.read_text(encoding="utf-8").replace(
                    "/usr/share/backgrounds/kanso/kanso-dark.png",
                    custom_wall,
                ),
                encoding="utf-8",
            )

            # Customize Acrylic blur tuning in wayfire.ini
            wf_ini = cfg / "wayfire.ini"
            wf_text = wf_ini.read_text(encoding="utf-8")
            wf_text = wf_text.replace("noise_strength = 0.020", "noise_strength = 0.042")
            wf_text = wf_text.replace("vibrancy = 0.25", "vibrancy = 0.65")
            wf_text = wf_text.replace("contrast = 1.00", "contrast = 1.18")
            wf_ini.write_text(wf_text, encoding="utf-8")

            # Place spy executables on PATH to prove --home <tmp> never runs live commands
            spy_dir = Path(tmp) / "spy-bin"
            spy_dir.mkdir()
            spy_log = Path(tmp) / "spy.log"
            for tool in ("gsettings", "awww", "kanso-notifications", "kanso-launcher", "kanso-settings"):
                spy = spy_dir / tool
                spy.write_text(f"#!/usr/bin/env bash\necho {tool} \"$@\" >> {str(spy_log)!r}\n", encoding="utf-8")
                spy.chmod(0o755)

            env = _theme_env({"PATH": f"{spy_dir}:{os.environ.get('PATH', '')}"})

            # Dry-run with custom wallpaper must NOT plan `awww img`
            dry_proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--dry-run", "--mode", "light", "--home", str(home)],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(dry_proc.returncode, 0, dry_proc.stderr)
            self.assertIn("[DRY-RUN] exec gsettings", dry_proc.stdout)
            self.assertNotIn("exec awww img", dry_proc.stdout)

            # Real run against --home <tmp> must preserve custom wallpaper & blur values and skip live cmds
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse(spy_log.exists(), "Live desktop commands must not run for non-live --home")
            self.assertIn(f"path = {custom_wall}", hypr_conf.read_text(encoding="utf-8"))

            wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
            wf_parser.read_string(wf_ini.read_text(encoding="utf-8"))
            self.assertEqual(wf_parser["blur"]["noise_strength"], "0.042")
            self.assertEqual(wf_parser["blur"]["vibrancy"], "0.65")
            self.assertEqual(wf_parser["blur"]["contrast"], "1.18")
            self.assertEqual(wf_parser["blur"]["tint_color"], "1.000 1.000 1.000 1.000")
            self.assertEqual(wf_parser["blur"]["tint_alpha"], "0.06")

    def test_shipped_wayfire_ini_excludes_required_overlays_from_fade(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
        fade_expr = wf_parser["animate"]["fade_enabled_for"]
        self.assertIn('type equals "overlay"', fade_expr)
        for app_id in (
            "sfwbar-preview",
            "sfwbar-volume-osd",
            "kanso-extruded-tooltip",
            "kanso-extruded-overflow",
            "kanso-overflow-backdrop",
            "kanso-launcher",
            "kanso-launcher-backdrop",
            "kanso-switcher",
            "kanso-switcher-backdrop",
            "kanso-share-picker-backdrop",
            "kanso-volume",
            "kanso-volume-backdrop",
            "kanso-extruded-calendar",
            "kanso-calendar-backdrop",
            "kanso-window-menu-backdrop",
            "kanso-notifications",
            "kanso-notifications-backdrop",
            "kanso-notifications-toasts",
            "kanso-session-fade",
            "kanso-screenshot-freeze",
        ):
            self.assertIn(f'!(app_id is "{app_id}")', fade_expr)

    def test_shipped_wayfire_ini_animates_only_toplevel_windows(self) -> None:
        wf_parser = configparser.ConfigParser(interpolation=None, strict=False)
        wf_parser.read_string((SKEL_DIR / ".config" / "wayfire.ini").read_text(encoding="utf-8"))
        enabled_for = wf_parser["animate"]["enabled_for"]
        self.assertEqual(enabled_for, 'type equals "toplevel"')
        self.assertNotIn("x-or", enabled_for)

        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                check=False,
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            after_parser = configparser.ConfigParser(interpolation=None, strict=False)
            after_parser.read_string(
                (home / ".config" / "wayfire.ini").read_text(encoding="utf-8")
            )
            self.assertEqual(after_parser["animate"]["enabled_for"], enabled_for)

    def test_preserves_custom_outline_and_bevel_from_appearance_ini(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"
            (cfg / "kanso" / "appearance.ini").write_text(
                "[outline]\n"
                "enabled = false\n"
                "dark_color = #3366ff\n"
                "dark_opacity = 0.40\n"
                "light_color = #112233\n"
                "light_opacity = 0.25\n"
                "\n"
                "[bevel]\n"
                "enabled = true\n"
                "dark_color = #ffcc88\n"
                "dark_opacity = 0.60\n"
                "light_color = #ddeeff\n"
                "light_opacity = 0.80\n",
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
            p_light = configparser.ConfigParser(interpolation=None, strict=False)
            p_light.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_light["pixdecor"]["outline_width"], "0.0")
            self.assertEqual(p_light["pixdecor"]["outline_color"], "0.067 0.133 0.200 0.250")
            self.assertEqual(p_light["pixdecor"]["inactive_outline_color"], "0.067 0.133 0.200 0.137")
            self.assertEqual(p_light["pixdecor"]["top_bevel_width"], "2.0")
            self.assertEqual(p_light["pixdecor"]["top_bevel_color"], "0.867 0.933 1.000 0.800")
            self.assertEqual(p_light["pixdecor"]["inactive_top_bevel_color"], "0.867 0.933 1.000 0.431")

            proc_dark = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_dark.returncode, 0, proc_dark.stderr)
            p_dark = configparser.ConfigParser(interpolation=None, strict=False)
            p_dark.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_dark["pixdecor"]["outline_width"], "0.0")
            self.assertEqual(p_dark["pixdecor"]["outline_color"], "0.200 0.400 1.000 0.400")
            self.assertEqual(p_dark["pixdecor"]["inactive_outline_color"], "0.200 0.400 1.000 0.225")
            self.assertEqual(p_dark["pixdecor"]["top_bevel_width"], "2.0")
            self.assertEqual(p_dark["pixdecor"]["top_bevel_color"], "1.000 0.800 0.533 0.600")
            self.assertEqual(p_dark["pixdecor"]["inactive_top_bevel_color"], "1.000 0.800 0.533 0.267")

    def test_live_gtk3_theme_reloads_mode_and_accent_without_restart(self) -> None:
        if not Path("/usr/share/themes/adw-gtk3-dark/gtk-3.0/gtk.css").is_file():
            self.skipTest("Requires adw-gtk-theme")
        self.assertIsNotNone(shutil.which("cage"), "Install cage for the private Wayland test")

        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            code = f"""
import pathlib, sys
try:
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk, Gio
except Exception:
    sys.exit(0)

Gtk.init([])
win = Gtk.Window()
ctx = win.get_style_context()
ctx.add_class("thunar")
layout = Gtk.Box()
win.add(layout)
sidebar = Gtk.Box()
layout.add(sidebar)
sidebar.get_style_context().add_class("shortcuts-pane")
tree = Gtk.TreeView()
sidebar.add(tree)
tab = Gtk.Box()
layout.add(tab)
face = tab.get_style_context()
face.add_class("kanso-pane-tab")
face.add_class("active")
close = Gtk.Button()
close.get_style_context().add_class("kanso-pane-tab-close")
tab.add(close)

def check_thunar():
    fill = ctx.lookup_color("kanso_accent")[1]
    fg = ctx.lookup_color("kanso_accent_fg")[1]
    assert face.get_property("background-color", face.get_state()) == fill
    for control in (face, close.get_style_context()):
        assert control.get_color(control.get_state()) == fg
    flags = Gtk.StateFlags
    for state, role in (
        (flags.SELECTED, "selected_bg"),
        (flags.SELECTED | flags.PRELIGHT, "selected_hover_bg"),
        (flags.SELECTED | flags.BACKDROP, "selected_bg_backdrop"),
        (flags.PRELIGHT, "hover_bg"),
        (flags.PRELIGHT | flags.BACKDROP, "hover_bg_backdrop"),
    ):
        ok, color = ctx.lookup_color("kanso_thunar_" + role)
        assert ok and color.red == color.green == color.blue and 0 < color.alpha < 1, role
        assert tree.get_style_context().get_property("background-color", state) == color, role

g = Gio.Settings.new("org.gnome.desktop.interface")
g.set_string("gtk-theme", "Kanso-a-dark")
while Gtk.events_pending():
    Gtk.main_iteration()

def rgb(name):
    ok, col = ctx.lookup_color(name)
    assert ok, f"missing color {{name}}"
    return (round(col.red * 255), round(col.green * 255), round(col.blue * 255))

assert rgb("window_bg_color") == (28, 28, 28), rgb("window_bg_color")
assert rgb("accent_bg_color") == (0xE4, 0xE4, 0xE7), rgb("accent_bg_color")
check_thunar()

# Update Dark accent color -> flip Kanso-a-dark -> Kanso-b-dark (zero restart)
dark_tok = pathlib.Path({str(home / ".config" / "kanso" / "tokens-dark.css")!r})
dark_tok.write_text(dark_tok.read_text(encoding="utf-8").replace("#e4e4e7", "#4499ff"), encoding="utf-8")
g.set_string("gtk-theme", "Kanso-b-dark")
while Gtk.events_pending():
    Gtk.main_iteration()
assert rgb("window_bg_color") == (28, 28, 28), rgb("window_bg_color")
assert rgb("accent_bg_color") == (0x44, 0x99, 0xFF), rgb("accent_bg_color")
check_thunar()

# Switch Dark -> Light -> Kanso-a (zero restart)
g.set_string("gtk-theme", "Kanso-a")
while Gtk.events_pending():
    Gtk.main_iteration()
assert rgb("window_bg_color") == (246, 246, 246), rgb("window_bg_color")
assert rgb("accent_bg_color") == (0x3F, 0x3F, 0x46), rgb("accent_bg_color")
check_thunar()
"""
            proc = subprocess.run(
                [str(REPO_ROOT / "scripts/run-isolated-session.py"), "--", "env", "WLR_BACKENDS=headless",
                 "WLR_RENDERER=pixman", "GDK_BACKEND=wayland", "GIO_USE_VFS=local",
                 "timeout", "30", "cage", "--", "env",
                 f"HOME={home}", f"XDG_CONFIG_HOME={home / '.config'}",
                 f"XDG_DATA_HOME={home / '.local/share'}", sys.executable, "-c", code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f"stdout={proc.stdout}\nstderr={proc.stderr}")

    def test_wrapper_fails_closed_when_backend_missing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            env = dict(os.environ)
            env["KANSO_SETTINGS_BIN"] = str(Path(tmp) / "nonexistent-kanso-settings")
            proc = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 127)
            self.assertIn("requires the kanso-settings backend", proc.stderr)
            # No silent Python fallback mutation occurred
            self.assertEqual((home / ".config" / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "dark")

    def test_appearance_cli_mode_and_surface_opacity_atomic_and_isolated(self) -> None:
        settings_bin = _resolve_settings_bin()
        assert settings_bin is not None, "kanso-settings binary must be available for CLI test"
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"
            before_state = (cfg / "kanso" / "theme-state").read_text(encoding="utf-8")
            before_dark = (cfg / "kanso" / "tokens-dark.css").read_text(encoding="utf-8")

            # Dry-run with --mode light --surface-opacity 0.91 must plan against Light with zero mutations
            dry = subprocess.run(
                [
                    settings_bin,
                    "--home",
                    str(home),
                    "appearance",
                    "--mode",
                    "light",
                    "--surface-opacity",
                    "0.91",
                    "--dry-run",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertIn("mode=light", dry.stdout)
            self.assertIn("surface_opacity=0.91", dry.stdout)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8"), before_state)

            # Real apply switches to Light with 0.91 while keeping Dark at 0.50
            apply_light = subprocess.run(
                [
                    settings_bin,
                    "--home",
                    str(home),
                    "appearance",
                    "--mode",
                    "light",
                    "--surface-opacity",
                    "0.91",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(apply_light.returncode, 0, apply_light.stderr)
            self.assertEqual((cfg / "kanso" / "theme-state").read_text(encoding="utf-8").strip(), "light")
            self.assertEqual((cfg / "kanso" / "tokens-dark.css").read_text(encoding="utf-8"), before_dark)
            self.assertIn("rgba(246, 246, 246, 0.91)", (cfg / "kanso" / "tokens-light.css").read_text(encoding="utf-8"))

            app_ini = configparser.ConfigParser(interpolation=None, strict=False)
            app_ini.read_string((cfg / "kanso" / "appearance.ini").read_text(encoding="utf-8"))
            self.assertEqual(app_ini["meta"]["version"], "2")
            self.assertEqual(app_ini["material"]["dark_surface_opacity"], "0.50")
            self.assertEqual(app_ini["material"]["light_surface_opacity"], "0.91")

            # Round-trip back to Dark restores 0.50 without losing Light's 0.91
            to_dark = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(to_dark.returncode, 0, to_dark.stderr)
            to_light = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "light", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(to_light.returncode, 0, to_light.stderr)
            self.assertIn("rgba(246, 246, 246, 0.91)", (cfg / "kanso" / "tokens-light.css").read_text(encoding="utf-8"))
            self.assertIn("alpha=0.91", (cfg / "foot" / "theme-light.ini").read_text(encoding="utf-8"))
            self.assertIn("alpha=0.50", (cfg / "foot" / "theme-dark.ini").read_text(encoding="utf-8"))

    def test_preserves_per_mode_tint_from_appearance_ini(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = self._make_fake_home(tmp)
            cfg = home / ".config"
            (cfg / "kanso" / "appearance.ini").write_text(
                "[tint]\n"
                "dark_color = #1a2b3c\n"
                "dark_alpha = 0.35\n"
                "light_color = #ddeeff\n"
                "light_alpha = 0.22\n",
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
            p_light = configparser.ConfigParser(interpolation=None, strict=False)
            p_light.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_light["blur"]["tint_color"], "0.867 0.933 1.000 1.000")
            self.assertEqual(p_light["blur"]["tint_alpha"], "0.22")

            proc_dark = subprocess.run(
                [sys.executable, str(THEME_CLI), "--mode", "dark", "--home", str(home)],
                env=_theme_env(),
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_dark.returncode, 0, proc_dark.stderr)
            p_dark = configparser.ConfigParser(interpolation=None, strict=False)
            p_dark.read_string((cfg / "wayfire.ini").read_text(encoding="utf-8"))
            self.assertEqual(p_dark["blur"]["tint_color"], "0.102 0.169 0.235 1.000")
            self.assertEqual(p_dark["blur"]["tint_alpha"], "0.35")


if __name__ == "__main__":
    unittest.main()
