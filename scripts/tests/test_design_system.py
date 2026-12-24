#!/usr/bin/env python3
"""Check the global UI reference against Studio, the shared controls and both GTK themes."""

from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
import re
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import lint  # noqa: E402
import ui_policy  # noqa: E402

THEME = ROOT / "configs/skel/.config/kanso"
CRATES = ROOT / "apps/kanso-studio/crates"
STUDIO = CRATES / "kanso-studio-ui/src"
UI = ROOT / "apps/kanso-ui/src"
RULES = (ROOT / "docs/design-system.md").read_text(encoding="utf-8")


class TestDesignSystem(unittest.TestCase):
    def test_default_menu_contract_covers_widget_overrides_and_studio(self):
        self.assertEqual(list(lint.default_menu_violations(ROOT)), [])
        bar = THEME.parent / "sfwbar/sfwbar.config"
        read = Path.read_text
        for source, override in (
            (bar, "menu#taskbar_menu menuitem { padding: 0 10px; }"),
            (bar, "menu.kanso-extruded menuitem { margin: 0; }"),
            (bar, "menu#clock menuitem:hover { min-height: 40px; }"),
            (bar, "menu menuitem { padding-bottom: 8px; }"),
            (THEME / "gtk-3.0.css",
             "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) { padding: 2px; }"),
            (THEME / "gtk-4.0.css", "popover.menu modelbutton { margin: 1px; }"),
            (STUDIO / "studio.css", "menu.studio-menu-popup.menu-snug menuitem { min-height: 22px; }"),
            (STUDIO / "studio.css", ".studio-menu-card.menu-quickbar { padding: 6px; }"),
            (STUDIO / "studio.css", "menu.studio-menu-popup menuitem { min-height: 30px; }"),
            (STUDIO / "studio.css", ".studio-menu-card separator.studio-menu-sep { margin: 0; }"),
        ):
            def drift(path, *args, **kwargs):
                return read(path, *args, **kwargs) + ("\n" + override if path == source else "")

            with self.subTest(override=override), patch.object(Path, "read_text", drift):
                errors = list(lint.default_menu_violations(ROOT))
                self.assertTrue(any(source.name in error for error in errors), errors)

    def test_every_studio_page_has_one_scope(self):
        # The sidebar catalog also supplies the CLI's accepted --page values.
        source = (STUDIO / "main.rs").read_text(encoding="utf-8")
        check = ui_policy.studio_index_violations
        self.assertEqual(list(check(source, RULES)), [])
        for key, scope in (("sound", "Examples"), ("menu-reference", "Production"),
                           ("menus", "Experiments")):
            entry = f"| `{key}` | {scope} |"
            self.assertIn(entry, RULES)
            self.assertTrue(list(check(source, RULES.replace(entry, ""))))
            wrong = "Examples" if scope == "Production" else "Production"
            self.assertTrue(list(check(source, RULES.replace(entry, f"| `{key}` | {wrong} |"))))
        swapped = source.replace('"buttons",', '"swap",').replace('"inputs",', '"buttons",')
        self.assertTrue(list(check(swapped.replace('"swap",', '"inputs",'), RULES)))
        self.assertTrue(list(check(source.replace('"inputs",', '"buttons",'), RULES)))

    def test_foundations_show_the_documented_colors(self):
        pages = (STUDIO / "pages.rs").read_text(encoding="utf-8")
        swatches = re.findall(r'"(kanso_\w+)",\s*"(studio-[\w-]+)"', pages)
        self.assertTrue(swatches)
        gallery = lint.parse_css_rules((STUDIO / "studio.css").read_text(encoding="utf-8"))
        documented = set(re.findall(r"@(kanso_\w+)", RULES))
        for token, sample in swatches:
            self.assertIn(token, documented)
            self.assertEqual(gallery["." + sample]["background"], "@" + token)

    def test_switch_accent_is_confined_to_the_thumb(self):
        for version in ("3.0", "4.0"):
            overlay = (THEME / f"gtk-{version}.css").read_text(encoding="utf-8")
            self.assertIn('@import url("switch.css");', overlay)
            self.assertNotIn("switch:checked", lint.parse_css_rules(overlay))
        for path, selector in (
            (UI / "components.css", "switch.ku-switch"),
            (THEME / "switch.css", "switch:not(.ku-switch)"),
        ):
            rules = lint.parse_css_rules(path.read_text(encoding="utf-8"))
            self.assertEqual(rules[selector + ":checked slider"]["background-color"], "@kanso_accent")
            self.assertEqual(rules.get(selector + ":checked", rules[selector]), rules[selector])

    def test_shared_and_gallery_colors_exist_in_both_modes(self):
        documented = set(re.findall(r"@(kanso_\w+)", RULES))
        for mode in ("dark", "light"):
            palette = (THEME / f"tokens-{mode}.css").read_text(encoding="utf-8")
            defined = set(re.findall(r"@define-color\s+(\w+)", palette))
            self.assertFalse(documented - defined, (mode, documented - defined))
            styles = [UI / "components.css", STUDIO / "studio.css", THEME / "switch.css"]
            if mode == "dark":
                styles.extend([UI / "components-dark.css", STUDIO / "studio-dark.css"])
            for path in styles:
                used = set(re.findall(r"@(kanso_\w+)", path.read_text(encoding="utf-8")))
                self.assertFalse(used - defined, (path, mode, used - defined))

    def test_gallery_type_roles_are_shared_and_documented(self):
        pages = (STUDIO / "pages.rs").read_text(encoding="utf-8")
        samples = pages.split("fn typography()", 1)[1].split("fn buttons()", 1)[0]
        samples += (UI / "category.rs").read_text(encoding="utf-8")
        roles = set(re.findall(r'"(kanso-[\w-]+)', samples))
        self.assertIn("kanso-body", roles)
        scale = lint.parse_css_rules((THEME / "typography.css").read_text(encoding="utf-8"))
        for role in roles:
            self.assertIn("." + role, scale)
            self.assertRegex(RULES, rf"\.{re.escape(role)}(?![\w-])")

    def test_typography_guard_rejects_fixed_sizes_in_standalone_styles(self):
        read = Path.read_text
        styles = (UI / "components.css", STUDIO / "studio-dark.css")

        def fixed_size(path, *args, **kwargs):
            css = read(path, *args, **kwargs)
            return css + "\n.bad { font-size: 15px; }" if path in styles else css

        result = lint.LintResult()
        with patch.object(Path, "read_text", fixed_size), redirect_stderr(StringIO()):
            lint.check_typography(result, _strict=True)
        for path in styles:
            prefix = f"{path.relative_to(ROOT).as_posix()}: fixed font-size"
            self.assertTrue(any(error.startswith(prefix) for error in result.errors), result.errors)

    def test_gtk_overlays_follow_shared_scrollbar_geometry(self):
        shared = lint.parse_css_rules((UI / "components.css").read_text(encoding="utf-8"))
        for toolkit in ("gtk-3.0", "gtk-4.0"):
            overlay = lint.parse_css_rules((THEME / f"{toolkit}.css").read_text(encoding="utf-8"))
            for axis, dimension in (("vertical", "min-width"), ("horizontal", "min-height")):
                bar = "scrollbar." + axis
                with self.subTest(toolkit=toolkit, axis=axis):
                    self.assertEqual(shared[bar][dimension], "14px")
                    self.assertEqual(shared[bar + " slider"][dimension], "4px")
                    for part in ("", " trough", " slider"):
                        self.assertEqual(overlay[bar + part], shared[bar + part])
                    for part in ("", " trough", " slider", " slider:hover", " slider:active"):
                        self.assertEqual(overlay["scrollbar" + part]["transition"], "none")
                        self.assertEqual(shared["scrollbar" + part]["transition"], "none")
        self.assertNotIn("ku-compact-scroll", (UI / "components.css").read_text(encoding="utf-8"))
        # Decision 6A: no native app may override scrollbar target or thumb dimensions.
        import ui_policy  # noqa: E402
        for path in sorted((ROOT / "apps").glob("*/crates/*-ui/src/**/*")):
            if path.suffix not in {".rs", ".css"}:
                continue
            text = path.read_text(encoding="utf-8")
            styles = list(ui_policy.embedded_styles(ui_policy.production(text))) if path.suffix == ".rs" else [text]
            for style in styles:
                for selector, props in lint.parse_css_rules(style).items():
                    if re.search(r"\bscrollbar\b", selector):
                        for dim in ("min-width", "min-height"):
                            self.assertNotIn(
                                dim,
                                props,
                                f"{path.relative_to(ROOT)} overrides {dim} on {selector}",
                            )

    def test_native_scrollbar_targets_stay_clear_of_content(self):
        for path in (ROOT / "apps").glob("*/crates/*-ui/src/**/*.rs"):
            code = ui_policy.RUST_LITERAL.sub(" ", ui_policy.production(path.read_text()))
            self.assertNotRegex(code, r"\.(?:set_)?overlay_scrolling\s*\(\s*true\s*\)", str(path))

    def test_kvantum_scrollbar_geometry(self):
        from configparser import ConfigParser
        from xml.etree import ElementTree

        for mode in ("Dark", "Light"):
            name = f"KansoAcrylic{mode}"
            theme = ROOT / "configs/kvantum" / name
            config = ConfigParser(interpolation=None)
            config.read(theme / f"{name}.kvconfig")
            general = config["%General"]
            self.assertFalse(general.getboolean("transient_scrollbar"))
            self.assertEqual(general.getint("scroll_width"), 14)
            self.assertEqual(general.getint("scroll_min_extent"), 44)
            slider = config["ScrollbarSlider"]
            self.assertEqual(slider.getint("frame.left"), 5)
            self.assertEqual(slider.getint("frame.right"), 5)
            svg = ElementTree.parse(theme / f"{name}.svg")
            grip = svg.find(f".//*[@id='{slider['interior.element']}-normal']")
            self.assertEqual(grip.get("width"), "4")
            tokens = (THEME / f"tokens-{mode.lower()}.css").read_text()
            self.assertRegex(tokens, rf"@define-color kanso_fg_disabled\s+{grip.get('fill')};")

    def test_gtk_overlays_follow_shared_slider_geometry(self):
        shared = lint.parse_css_rules((UI / "components.css").read_text(encoding="utf-8"))
        self.assertEqual(shared["scale.ku-scale.horizontal trough"]["min-height"], "6px")
        self.assertEqual(shared["scale.ku-scale.horizontal highlight"]["min-height"], "6px")
        self.assertEqual(shared["scale.ku-scale.horizontal slider"]["min-width"], "10px")
        self.assertEqual(shared["scale.ku-scale.horizontal slider"]["min-height"], "18px")
        self.assertEqual(shared["scale.ku-scale.horizontal slider"]["margin"], "-6px -2px")
        self.assertEqual(shared["scale.ku-scale.horizontal slider"]["border-radius"], "5px")
        self.assertEqual(shared["scale.ku-scale.horizontal slider"]["border"], "none")
        for toolkit, trough_sel, slider_sel in (
            (
                "gtk-3.0",
                "scale.horizontal:not(.color):not(.ku-scale) trough",
                "scale.horizontal:not(.color):not(.ku-scale) slider",
            ),
            (
                "gtk-4.0",
                "scale.horizontal:not(.color) > trough",
                "scale.horizontal:not(.color) > trough > slider",
            ),
        ):
            overlay = lint.parse_css_rules((THEME / f"{toolkit}.css").read_text(encoding="utf-8"))
            with self.subTest(toolkit=toolkit):
                self.assertEqual(overlay[trough_sel]["min-height"], "6px")
                for prop in ("min-width", "min-height", "margin", "border-radius", "border"):
                    self.assertEqual(overlay[slider_sel][prop], shared["scale.ku-scale.horizontal slider"][prop])

    def test_accented_selection_matches_thunar_tabs(self):
        shared = lint.parse_css_rules((UI / "components.css").read_text(encoding="utf-8"))
        strip = ".ku-segmented.ku-accented .ku-segmented-strip"
        self.assertEqual(shared[f"{strip}.ku-segment-face"]["background-color"], "@kanso_accent")
        for child in ("", " image"):
            self.assertEqual(shared[f"{strip} button.ku-button:checked{child}"]["color"], "@kanso_accent_fg")

        overlay = lint.parse_css_rules((THEME / "gtk-3.0.css").read_text(encoding="utf-8"))
        for selector in (
            ".thunar .kanso-pane-tab.active",
            ".thunar notebook > header > tabs > tab.reorderable-page:checked",
            ".thunar notebook > header > tabs > tab:not(.reorderable-page):checked",
        ):
            for state in ("", ":backdrop"):
                rule = overlay[selector + state]
                self.assertEqual(rule["background-color"], "@kanso_accent")
                self.assertEqual(rule["color"], "@kanso_accent_fg")
        for close in (
            ".thunar .kanso-pane-tab.active button.kanso-pane-tab-close",
            ".thunar notebook > header > tabs > tab:checked button.flat",
        ):
            self.assertEqual(overlay[close]["color"], "@kanso_accent_fg")
            palette = (THEME / "thunar-tokens.css").read_text(encoding="utf-8")
            for state, role, opacity in ((":hover", "hover", "0.12"), (":active", "pressed", "0.22")):
                token = f"kanso_tab_close_{role}"
                self.assertEqual(overlay[close + state]["background-color"], f"@{token}")
                self.assertIn(f"@define-color {token} alpha(@kanso_accent_fg, {opacity});", palette)
        self.assertNotIn("background-color", overlay[".thunar .kanso-pane-tab.active.dragging"])

    def test_shared_segmented_geometry_and_subtle_dome_defaults(self):
        dome_gradient = "linear-gradient(to bottom, alpha(white, 0.11), transparent 50%, alpha(black, 0.07))"
        shared = lint.parse_css_rules((UI / "components.css").read_text(encoding="utf-8"))
        self.assertEqual(shared[".ku-segmented"]["padding"], "3px")
        self.assertEqual(shared[".ku-segmented"]["border-radius"], "10px")
        self.assertEqual(shared[".ku-segmented.ku-compact"]["border-radius"], "9px")
        self.assertEqual(shared[".ku-segmented.ku-compact.ku-icon-only"]["padding"], "2px")
        self.assertEqual(shared[".ku-segmented.ku-compact.ku-icon-only"]["border-radius"], "9px")
        face = shared[".ku-segmented-strip.ku-segment-face"]
        self.assertEqual(face["border-radius"], "7px")
        self.assertEqual(face["background-color"], "@ku_segment_face")
        self.assertEqual(face["background-image"], dome_gradient)
        self.assertEqual(
            shared[".ku-segmented.ku-compact .ku-segmented-strip.ku-segment-face"]["border-radius"],
            "6px",
        )
        self.assertEqual(
            shared[".ku-segmented.ku-compact.ku-icon-only .ku-segmented-strip.ku-segment-face"]["border-radius"],
            "7px",
        )
        overlay = lint.parse_css_rules((THEME / "gtk-3.0.css").read_text(encoding="utf-8"))
        self.assertEqual(overlay[".thunar .path-bar"]["border-radius"], "10px")
        self.assertEqual(overlay[".thunar .path-bar.linked > button.location-button"]["border-radius"], "7px")
        self.assertEqual(
            overlay[".thunar .path-bar.linked > button.location-button:checked"]["background-color"],
            "@kanso_tab_satin_face",
        )
        self.assertEqual(
            overlay[".thunar .path-bar.linked > button.location-button:checked"]["background-image"],
            dome_gradient,
        )
        self.assertEqual(overlay[".thunar .kanso-pane-tab-bar"]["box-shadow"], "none")
        self.assertEqual(overlay[".thunar notebook > header.top"]["box-shadow"], "none")
        self.assertEqual(overlay[".thunar scrolledwindow.kanso-pane-tab-scroll"]["border-radius"], "9px")
        self.assertEqual(overlay[".thunar .kanso-pane-tab"]["border-radius"], "6px")
        self.assertEqual(overlay[".thunar .kanso-pane-tab.active"]["background-image"], dome_gradient)
        self.assertEqual(overlay[".thunar .standard-view:not(:drop(active))"]["border-top-width"], "0")
        self.assertEqual(overlay[".thunar .standard-view:not(:drop(active))"]["border-top-color"], "transparent")
        self.assertEqual(
            overlay[".thunar .standard-view treeview.view header"]["background-color"],
            "transparent",
        )
        header_btn = overlay[".thunar .standard-view treeview.view header button"]
        self.assertEqual(header_btn["min-height"], "24px")
        self.assertEqual(header_btn["font-size"], "0.9rem")
        self.assertEqual(header_btn["font-weight"], "500")
        self.assertEqual(header_btn["background-color"], "transparent")
        self.assertEqual(
            overlay[".thunar .standard-view treeview.view header button:active"]["background-color"],
            "@kanso_pressed",
        )
        self.assertEqual(
            overlay[".thunar .standard-view treeview.view header button image"]["color"],
            "@kanso_fg_muted",
        )

    def test_gtk4_menu_has_only_one_frame(self):
        overlay = lint.parse_css_rules((THEME / "gtk-4.0.css").read_text())
        self.assertEqual(overlay["popover.menu > contents"]["padding"], "4px")
        for inner in ("stack", "scrolledwindow > viewport > stack"):
            self.assertEqual(overlay[f"popover.menu > contents > {inner} > box"]["padding"], "0")

    def test_gtk3_context_menus_follow_kanso_ui_rules(self):
        overlay = lint.parse_css_rules((THEME / "gtk-3.0.css").read_text(encoding="utf-8"))
        geometry = lint.parse_css_rules((THEME / "geometry.css").read_text(encoding="utf-8"))
        menu_sel = "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded)"
        csd_menu_sel = ".csd " + menu_sel

        # The shared layer also covers .ku-actions, which has its own density.
        shared = lint.parse_css_rules((THEME / "extruded.css").read_text())
        surface = csd_menu_sel.replace(":not(.ku-actions)", "")
        decoration = "window.popup:not(.kanso-extruded-shell) decoration"
        shadow = "0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow"
        bevel = "inset 0 2px 0 @kanso_top_bevel"
        self.assertEqual(shared[decoration]["box-shadow"], shadow)
        self.assertEqual(shared[decoration]["border"], "none")
        self.assertEqual(shared[surface]["background-color"], "@kanso_bg_menu")
        self.assertEqual(shared[surface]["border"], "1px solid @kanso_shell_outline")
        self.assertEqual(shared[surface]["border-radius"], "10px")
        self.assertEqual(shared[surface]["box-shadow"], bevel)
        for node in (surface, decoration):
            self.assertEqual(geometry[node]["border-radius"], "10px")
        for mode in ("dark", "light"):
            self.assertIn("@define-color kanso_bg_menu      mix(@kanso_bg_popover, "
                          "alpha(@kanso_bg_popover, 2), 0.4);", (THEME / f"tokens-{mode}.css").read_text())
        gtk4 = lint.parse_css_rules((THEME / "gtk-4.0.css").read_text())
        self.assertEqual(gtk4["popover > contents"]["background-color"], "@kanso_bg_popover")
        self.assertEqual(gtk4["popover.menu > contents"]["background-color"], "@kanso_bg_menu")
        self.assertEqual(" ".join(gtk4["popover.menu > contents"]["box-shadow"].split()), f"{bevel}, {shadow}")
        self.assertEqual(overlay[csd_menu_sel]["margin"], "0")
        self.assertEqual(overlay[csd_menu_sel]["padding"], "4px")
        self.assertEqual(geometry[csd_menu_sel]["border-radius"], "10px")
        self.assertEqual(geometry[menu_sel + " menuitem"]["border-radius"], "6px")

        self.assertEqual(geometry["popover.menu modelbutton"]["border-radius"], "6px")
        quick = menu_sel + " menuitem.kanso-menu-quick-item"
        self.assertEqual(overlay[quick]["min-height"], "30px")
        trash = menu_sel + " menuitem.kanso-quick-trash:hover:not(:disabled)"
        self.assertEqual(overlay[trash]["color"], "@kanso_urgent")

        # Shared menu item geometry, tokens, states and transitions.
        item = overlay[menu_sel + " menuitem"]
        self.assertEqual(item["min-height"], "20px")
        self.assertEqual(item["padding"], "3px 8px")
        self.assertEqual(item["margin"], "0")
        self.assertEqual(item["border-radius"], "6px")
        self.assertEqual(item["color"], "@kanso_fg")
        self.assertIn("120ms ease-out", item["transition"])
        self.assertEqual(overlay[menu_sel + " menuitem:hover"]["background-color"], "@kanso_hover")
        self.assertEqual(overlay[menu_sel + " menuitem:active"]["background-color"], "@kanso_pressed")
        self.assertEqual(overlay[menu_sel + " menuitem:disabled"]["color"], "@kanso_fg_disabled")
        self.assertEqual(overlay[menu_sel + " menuitem:disabled:hover"]["background-color"], "transparent")

        # Translucent inset separators, quiet bare check/radio marks and translucent scroll caps.
        sep = overlay[menu_sel + " separator"]
        self.assertEqual(sep["background-color"], "@kanso_border")
        self.assertEqual(sep["margin"], "3px 6px")
        self.assertEqual(overlay[menu_sel + " menuitem arrow"]["color"], "@kanso_fg_muted")
        self.assertEqual(overlay[menu_sel + " menuitem:hover arrow"]["color"], "@kanso_fg")
        self.assertEqual(overlay[menu_sel + " menuitem accelerator"]["color"], "@kanso_fg_muted")
        for kind in ("check", "radio"):
            off = overlay[f"{menu_sel} menuitem {kind}"]
            self.assertEqual(off["background-color"], "transparent")
            self.assertEqual(off["border-color"], "transparent")
            self.assertEqual(off["color"], "transparent")
            on = overlay[f"{menu_sel} menuitem {kind}:checked"]
            self.assertEqual(on["background-color"], "transparent")
            self.assertEqual(on["border-color"], "transparent")
            self.assertEqual(on["color"], "@kanso_accent_text")
            dis = overlay[f"{menu_sel} menuitem {kind}:checked:disabled"]
            self.assertEqual(dis["color"], "@kanso_fg_disabled")
        self.assertEqual(overlay[menu_sel + " > arrow"]["background-color"], "transparent")
        self.assertEqual(overlay[menu_sel + " > arrow:hover"]["background-color"], "@kanso_hover")

        for kind in ("check", "radio"):
            self.assertEqual(gtk4[f"popover.menu {kind}"]["background-color"], "transparent")
            self.assertEqual(gtk4[f"popover.menu {kind}"]["border-color"], "transparent")
            self.assertEqual(gtk4[f"popover.menu {kind}"]["color"], "transparent")
            self.assertEqual(gtk4[f"popover.menu {kind}:checked"]["background-color"], "transparent")
            self.assertEqual(gtk4[f"popover.menu {kind}:checked"]["border-color"], "transparent")
            self.assertEqual(gtk4[f"popover.menu {kind}:checked"]["color"], "@kanso_accent_text")
            self.assertEqual(gtk4[f"popover.menu {kind}:checked:disabled"]["color"], "@kanso_fg_disabled")
