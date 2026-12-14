#!/usr/bin/env python3
"""Unit tests for the Kanso OS shared dynamic typography system."""

from __future__ import annotations

import hashlib
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import lint  # noqa: E402


class TestKansoTypography(unittest.TestCase):
    def test_lint_check_typography_passes_on_repo(self) -> None:
        res = lint.LintResult()
        lint.check_typography(res, _strict=True)
        self.assertEqual(res.errors, [], f"Unexpected typography lint errors: {res.errors}")
        self.assertTrue(res.passes)

    def test_parse_css_rules_handles_grouped_selectors_and_comments(self) -> None:
        sample = """
        /* .kanso-title-4 { font-size: 9.0rem; } */
        .kanso-title-4,
        .title-4,
        headerbar .title {
            font-size: 1.3rem;
            font-weight: 700;
        }
        """
        rules = lint.parse_css_rules(sample)
        expected = {"font-size": "1.3rem", "font-weight": "700"}
        self.assertEqual(rules[".kanso-title-4"], expected)
        self.assertEqual(rules[".title-4"], expected)
        self.assertEqual(rules["headerbar .title"], expected)

    def test_category_name_and_group_scale(self) -> None:
        typo_css = REPO_ROOT / "configs/skel/.config/kanso/typography.css"
        rules = lint.parse_css_rules(typo_css.read_text(encoding="utf-8"))
        for role, size, weight in ((".kanso-subtitle", 1.2, "700"), (".kanso-body-medium", 1.0, "500")):
            with self.subTest(role=role):
                self.assertAlmostEqual(float(rules[role]["font-size"].removesuffix("rem")), size)
                self.assertEqual(rules[role]["font-weight"], weight)

    def test_window_title_role_is_default_size_bold_and_translucent(self) -> None:
        typo_css = (REPO_ROOT / "configs/skel/.config/kanso/typography.css").read_text(encoding="utf-8")
        rules = lint.parse_css_rules(typo_css)
        body = float(rules[".kanso-body"]["font-size"].removesuffix("rem"))
        wt_rule = rules[".kanso-window-title"]
        wt = float(wt_rule["font-size"].removesuffix("rem"))
        self.assertAlmostEqual(wt, body)
        self.assertEqual(wt_rule["font-weight"], "700")
        self.assertAlmostEqual(float(wt_rule["opacity"]), 0.6)
        self.assertEqual(rules["headerbar .title"], wt_rule)
        self.assertEqual(rules[".titlebar .title"], wt_rule)
        self.assertEqual(rules["windowtitle > .title"], wt_rule)

        wf_text = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        self.assertIn("title_font = Google Sans Bold 10", wf_text)
        self.assertIn("fg_text_color = 0.950 0.950 0.950 0.600", wf_text)
        self.assertIn("bg_text_color = 0.640 0.640 0.640 0.600", wf_text)

    def test_gtk3_and_gtk4_parse_typography_and_overlays_without_errors(self) -> None:
        gtk3_css = REPO_ROOT / "configs/skel/.config/kanso/gtk-3.0.css"
        gtk4_css = REPO_ROOT / "configs/skel/.config/kanso/gtk-4.0.css"
        typo_css = REPO_ROOT / "configs/skel/.config/kanso/typography.css"

        for gtk_ver, target in (("3.0", gtk3_css), ("3.0", typo_css), ("4.0", gtk4_css), ("4.0", typo_css)):
            code = f"""
import sys
try:
    import gi
    gi.require_version("Gtk", "{gtk_ver}")
    from gi.repository import Gtk
except Exception:
    sys.exit(0)
p = Gtk.CssProvider()
errors = []
p.connect("parsing-error", lambda _p, _s, err: errors.append(str(err)))
p.load_from_path({str(target)!r})
if errors:
    print("\\n".join(errors), file=sys.stderr)
    sys.exit(2)
"""
            proc = subprocess.run(
                [sys.executable, "-c", code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(
                proc.returncode,
                0,
                f"GTK {gtk_ver} CSS parsing failed for {target.name}: {proc.stderr}",
            )

    def test_pixdecor_title_text_alpha_patch(self) -> None:
        patch_path = REPO_ROOT / "packages/pixdecor/title-text-alpha.patch"
        pkgbuild_path = REPO_ROOT / "packages/pixdecor/PKGBUILD"
        self.assertTrue(patch_path.is_file(), "Missing packages/pixdecor/title-text-alpha.patch")

        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("active ? fg_text.a : bg_text.a", patch_text)
        self.assertIn("deco->invalidate_title();", patch_text)

        digest = hashlib.sha256(patch_path.read_bytes()).hexdigest()
        pkgbuild_text = pkgbuild_path.read_text(encoding="utf-8")
        self.assertIn("'title-text-alpha.patch'", pkgbuild_text)
        self.assertIn(f"'{digest}'", pkgbuild_text)
        self.assertIn('patch -Np1 -i "${srcdir}/title-text-alpha.patch"', pkgbuild_text)

    def test_fontconfig_variable_rules_are_per_family_and_non_clobbering(self) -> None:
        sys_conf = REPO_ROOT / "configs/etc/fonts/conf.d/65-kanso-variable-fonts.conf"
        user_conf = REPO_ROOT / "configs/skel/.config/fontconfig/conf.d/50-kanso-settings.conf"
        legacy_conf = REPO_ROOT / "configs/skel/.config/fontconfig/fonts.conf"

        self.assertTrue(sys_conf.is_file(), f"Missing {sys_conf}")
        self.assertTrue(user_conf.is_file(), f"Missing {user_conf}")
        self.assertFalse(
            legacy_conf.exists(),
            "Legacy skel fontconfig/fonts.conf should be replaced by conf.d/50-kanso-settings.conf",
        )

        # Every <match> editing variable=true across both files MUST be scoped with:
        # 1. <test name="family" qual="first" compare="eq"> (never matches fallback lists on static fonts)
        # 2. <test name="charset" qual="all" compare="eq"> (never blocks emoji/CJK glyph fallback)
        sys_variable_families: list[str] = []
        for conf in (sys_conf, user_conf):
            root = ET.fromstring(conf.read_text(encoding="utf-8"))
            for match in root.findall("match"):
                edits_variable = any(
                    edit.attrib.get("name") == "variable" for edit in match.findall("edit")
                )
                if not edits_variable:
                    continue
                self.assertEqual(match.attrib.get("target"), "pattern")
                family_tests = [
                    t
                    for t in match.findall("test")
                    if t.attrib.get("name") == "family"
                    and t.attrib.get("qual") == "first"
                    and t.attrib.get("compare") == "eq"
                ]
                self.assertTrue(
                    family_tests,
                    f"variable=true match without qual='first' family test found in {conf}",
                )
                charset_guards = [
                    t
                    for t in match.findall("test")
                    if t.attrib.get("name") == "charset"
                    and t.attrib.get("qual") == "all"
                    and t.attrib.get("compare") == "eq"
                ]
                self.assertTrue(
                    charset_guards,
                    f"variable=true match without absent-charset guard found in {conf}",
                )
                if conf == sys_conf:
                    for test in family_tests:
                        for s in test.findall("string"):
                            if s.text:
                                sys_variable_families.append(s.text.strip())
        self.assertIn("Google Sans", sys_variable_families)
        self.assertIn("Google Sans Flex", sys_variable_families)
        self.assertIn("Google Sans Code", sys_variable_families)

    def test_wayfire_electron_acrylic_rule_uses_exact_app_id_matching(self) -> None:
        wf_text = (REPO_ROOT / "configs/skel/.config/wayfire.ini").read_text(encoding="utf-8")
        self.assertIn(
            'rule_electron_acrylic = on created if (app_id is "code" | app_id is "code-oss" | app_id is "discord" | app_id is "obsidian") then set alpha 0.90',
            wf_text,
        )
        self.assertNotIn('app_id contains "code"', wf_text)


if __name__ == "__main__":
    unittest.main()
