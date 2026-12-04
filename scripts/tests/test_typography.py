#!/usr/bin/env python3
"""Unit tests for the Kanso OS shared dynamic typography system."""

from __future__ import annotations

import subprocess
import sys
import unittest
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

    def test_window_title_role_is_smaller_than_title_4_and_bound_to_headers(self) -> None:
        typo_css = (REPO_ROOT / "configs/skel/.config/kanso/typography.css").read_text(encoding="utf-8")
        rules = lint.parse_css_rules(typo_css)
        t4 = float(rules[".kanso-title-4"]["font-size"].removesuffix("rem"))
        wt = float(rules[".kanso-window-title"]["font-size"].removesuffix("rem"))
        self.assertLess(wt, t4)
        self.assertEqual(rules["headerbar .title"], rules[".kanso-window-title"])
        self.assertEqual(rules[".titlebar .title"], rules[".kanso-window-title"])
        self.assertEqual(rules["windowtitle > .title"], rules[".kanso-window-title"])

    def test_gtk3_and_gtk4_parse_typography_and_overlays_without_errors(self) -> None:
        gtk3_css = REPO_ROOT / "configs/skel/.config/gtk-3.0/gtk.css"
        gtk4_css = REPO_ROOT / "configs/skel/.config/gtk-4.0/gtk.css"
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


if __name__ == "__main__":
    unittest.main()
