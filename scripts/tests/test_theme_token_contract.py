#!/usr/bin/env python3
"""Fail-closed contract tests for Kanso OS's Dual-Mode (Dark/Light) Semantic Token Architecture.

Enforces:
1. Full required semantic token vocabulary in both tokens-dark.css and tokens-light.css.
2. Zero inline alpha-stacking (alpha(@kanso_...), alpha(@card_bg_color...), alpha(@popover_bg_color...),
   alpha(currentColor, ...)) or hardcoded close/urgent RGBA literals across production CSS and Rust UI.
3. Zero embedded Dark-only FALLBACK_TOKENS blocks or forced tokens-dark.css fallback paths in app style.rs.
4. Two-layer (/etc/skel base + user override) token loading across GTK wrappers, sfwbar, and all 11 apps.
5. WCAG 2.1 contrast invariants across both Dark and Light default palettes (including Light over black).
6. Kvantum Light SVG tooltip surface integrity (light #fafafa body, never dark #0a0a0a).
"""

from __future__ import annotations

from pathlib import Path
import re
import unittest
import xml.etree.ElementTree as ET

REPO_ROOT = Path(__file__).resolve().parents[2]
SKEL_KANSO = REPO_ROOT / "configs" / "skel" / ".config" / "kanso"
TOKENS_DARK = SKEL_KANSO / "tokens-dark.css"
TOKENS_LIGHT = SKEL_KANSO / "tokens-light.css"

REQUIRED_SEMANTIC_TOKENS: tuple[str, ...] = (
    # Core surfaces & chrome
    "kanso_bg",
    "kanso_bg_elevated",
    "kanso_bg_popover",
    "kanso_bg_menu",
    "kanso_bg_bar",
    "kanso_bg_recessed",
    "kanso_border",
    "kanso_border_hi",
    "kanso_outline",
    "kanso_shell_outline",
    "kanso_top_bevel",
    "kanso_top_bevel_inactive",
    # Interactive & indicator roles
    "kanso_control_bg",
    "kanso_hover",
    "kanso_pressed",
    "kanso_subtle_hover",
    "kanso_subtle_border",
    "kanso_control_edge",
    "kanso_focus_ring",
    "kanso_bar_indicator",
    "kanso_tab_selected",
    "kanso_tab_selected_inactive",
    "kanso_shadow",
    # Text & accent roles
    "kanso_fg",
    "kanso_fg_muted",
    "kanso_fg_disabled",
    "kanso_active",
    "kanso_accent",
    "kanso_accent_fg",
    "kanso_accent_text",
    "kanso_accent_subtle",
    "kanso_accent_hover",
    "kanso_accent_edge",
    # Status & window close roles
    "kanso_urgent",
    "kanso_urgent_subtle",
    "kanso_urgent_hover",
    "kanso_urgent_edge",
    "kanso_close_hover",
    "kanso_close_pressed",
    "kanso_close_fg",
    # Per-mode Thunar roles
    "kanso_thunar_selected_bg",
    "kanso_thunar_selected_hover_bg",
    "kanso_thunar_selected_bg_backdrop",
    "kanso_thunar_hover_bg",
    "kanso_thunar_hover_bg_backdrop",
    "kanso_thunar_highlight_alpha",
    "kanso_thunar_highlight_alpha_backdrop",
)

NATIVE_APP_STYLE_FILES: tuple[Path, ...] = (
    REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-launcher/crates/kanso-launcher-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-notifications/crates/kanso-notifications-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-volume/crates/kanso-volume-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-switcher/crates/kanso-switcher-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-calendar/crates/kanso-calendar-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-window-menu/crates/kanso-window-menu-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-share-picker/crates/kanso-share-picker-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-prompter/crates/kanso-prompter-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-appimage/crates/kanso-appimage-ui/src/style.rs",
    REPO_ROOT / "apps/kanso-flatpak/crates/kanso-flatpak-ui/src/style.rs",
)

PRODUCTION_STYLE_CONSUMERS: tuple[Path, ...] = (
    SKEL_KANSO / "gtk-3.0.css",
    SKEL_KANSO / "gtk-4.0.css",
    SKEL_KANSO / "extruded.css",
    REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config",
    REPO_ROOT / "configs/etc/greetd/kanso-regreet.css",
    REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/taskbar.rs",
    *NATIVE_APP_STYLE_FILES,
)

FORBIDDEN_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("inline alpha(@kanso_...)", re.compile(r"alpha\(\s*@kanso_")),
    ("inline alpha(@card_bg_color...)", re.compile(r"alpha\(\s*@card_bg_color")),
    ("inline alpha(@popover_bg_color...)", re.compile(r"alpha\(\s*@popover_bg_color")),
    ("inline alpha(currentColor...)", re.compile(r"alpha\(\s*currentColor")),
    ("hardcoded close-hover RGBA", re.compile(r"rgba\(\s*225\s*,\s*29\s*,\s*72")),
    ("hardcoded close-pressed RGBA", re.compile(r"rgba\(\s*190\s*,\s*18\s*,\s*60")),
    ("hardcoded salmon urgent RGBA", re.compile(r"rgba\(\s*248\s*,\s*113\s*,\s*113")),
)

_DEFINE_RE = re.compile(r"^@define-color\s+([A-Za-z0-9_]+)\s+([^;]+);")
_RGBA_RE = re.compile(r"^rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([0-9.]+)\s*\)$")
_HEX_RE = re.compile(r"^#([0-9a-fA-F]{6})$")


def _parse_tokens(path: Path) -> dict[str, str]:
    tokens: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        m = _DEFINE_RE.match(line.strip())
        if m:
            tokens[m.group(1)] = m.group(2).strip()
    return tokens


def _to_rgba(raw: str) -> tuple[float, float, float, float]:
    m_hex = _HEX_RE.match(raw)
    if m_hex:
        val = int(m_hex.group(1), 16)
        return ((val >> 16) / 255.0, ((val >> 8) & 0xFF) / 255.0, (val & 0xFF) / 255.0, 1.0)
    m_rgba = _RGBA_RE.match(raw)
    if m_rgba:
        return (
            int(m_rgba.group(1)) / 255.0,
            int(m_rgba.group(2)) / 255.0,
            int(m_rgba.group(3)) / 255.0,
            float(m_rgba.group(4)),
        )
    raise AssertionError(f"Unsupported token color literal: {raw!r}")


def _composite(fg: tuple[float, float, float, float], bg: tuple[float, float, float]) -> tuple[float, float, float]:
    a = fg[3]
    return (
        fg[0] * a + bg[0] * (1.0 - a),
        fg[1] * a + bg[1] * (1.0 - a),
        fg[2] * a + bg[2] * (1.0 - a),
    )


def _rel_luminance(rgb: tuple[float, float, float]) -> float:
    def lin(c: float) -> float:
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    return 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])


def _contrast_ratio(c1: tuple[float, float, float], c2: tuple[float, float, float]) -> float:
    l1, l2 = _rel_luminance(c1), _rel_luminance(c2)
    hi, lo = (l1, l2) if l1 >= l2 else (l2, l1)
    return (hi + 0.05) / (lo + 0.05)


class TestThemeTokenContract(unittest.TestCase):
    def test_thunar_inline_rename_has_neutral_recessed_focus(self) -> None:
        css = (SKEL_KANSO / "gtk-3.0.css").read_text()
        for state in (":focus", ":focus:hover", ":backdrop"):
            selector = re.escape(".thunar .standard-view entry" + state)
            rule = re.search(selector + r"(?=,|\s*\{)[^{}]*\{([^}]+)\}", css)
            self.assertIsNotNone(rule, state)
            face = rule.group(1)
            self.assertIn("border: 1px solid @kanso_border;", face)
            self.assertIn("background-color: @window_bg_color;", face)
            self.assertIn("@kanso_bg_recessed", face)
            self.assertIn("@kanso_field_shadow", face)
            self.assertNotIn("@kanso_accent", face)

    def test_both_palettes_define_full_semantic_token_contract(self) -> None:
        for path in (TOKENS_DARK, TOKENS_LIGHT):
            tokens = _parse_tokens(path)
            missing = [name for name in REQUIRED_SEMANTIC_TOKENS if name not in tokens]
            self.assertEqual(missing, [], f"{path.name} missing required semantic tokens: {missing}")

    def test_zero_inline_alpha_stacking_or_hardcoded_danger_literals_in_consumers(self) -> None:
        violations: list[str] = []
        for path in PRODUCTION_STYLE_CONSUMERS:
            rel = path.relative_to(REPO_ROOT)
            for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
                for label, pattern in FORBIDDEN_PATTERNS:
                    if pattern.search(line):
                        violations.append(f"{rel}:{lineno}: forbidden {label}: {line.strip()}")
        self.assertEqual(violations, [], "\n".join(violations))

    def test_no_embedded_dark_fallback_tokens_or_forced_dark_paths_in_native_apps(self) -> None:
        for path in NATIVE_APP_STYLE_FILES:
            rel = path.relative_to(REPO_ROOT)
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("const FALLBACK_TOKENS", text, f"{rel} must not embed FALLBACK_TOKENS")
            self.assertIn("kanso_ui::foundation::", text, rel)
            self.assertRegex(text, r"(?:Theme::load|LiveStyle::(?:install|with_frame))\(", rel)
            self.assertNotRegex(text, r'"[^"]*/tokens-(?:dark|light)\.css"', rel)
        shared = (REPO_ROOT / "apps/kanso-ui/src/foundation.rs").read_text(encoding="utf-8")
        self.assertIn('Path::new("/etc/skel/.config/kanso")', shared)
        self.assertIn("read(base.join(palette))", shared)
        self.assertIn("read(dir.join(palette))", shared)
        self.assertIn(r'format!("{installed}\n{user}")', shared)
        for mode in ("light", "dark"):
            self.assertIn(f'"tokens-{mode}.css"', shared)
            self.assertIn(f'configs/skel/.config/kanso/tokens-{mode}.css', shared)

    def test_two_layer_token_loading_in_gtk_wrappers_and_sfwbar_patch(self) -> None:
        themes_root = REPO_ROOT / "configs/skel/.local/share/themes"
        for slot in ("a", "b"):
            for variant in ("dark", "light"):
                name = f"Kanso-{slot}-dark" if variant == "dark" else f"Kanso-{slot}"
                for gtk_ver in ("gtk-3.0", "gtk-4.0"):
                    for fname, mode in (("gtk.css", variant), ("gtk-dark.css", "dark")):
                        p = themes_root / name / gtk_ver / fname
                        text = p.read_text(encoding="utf-8")
                        skel_import = f'@import url("file:///etc/skel/.config/kanso/tokens-{mode}.css");'
                        user_import = f'@import url("../../../../../.config/kanso/tokens-{mode}.css");'
                        self.assertIn(skel_import, text, f"{p} missing /etc/skel token base import")
                        self.assertIn(user_import, text, f"{p} missing user token override import")
                        self.assertLess(
                            text.index(skel_import),
                            text.index(user_import),
                            f"{p} must load /etc/skel base tokens BEFORE user override tokens",
                        )

        sfw_patch = (REPO_ROOT / "packages/sfwbar/live-appearance-tokens.patch").read_text(encoding="utf-8")
        self.assertIn("base_tokens", sfw_patch)
        self.assertIn("user_tokens", sfw_patch)
        self.assertIn("/etc/skel/.config/kanso", sfw_patch)

        regreet = (REPO_ROOT / "configs/etc/greetd/kanso-regreet.css").read_text(encoding="utf-8")
        self.assertIn('@import url("file:///etc/skel/.config/kanso/tokens-dark.css");', regreet)
        self.assertIn("@kanso_fg", regreet)
        self.assertIn("@kanso_accent", regreet)
        self.assertIn("@kanso_accent_fg", regreet)

    def test_wcag_contrast_bounds_across_dark_and_light_tokens(self) -> None:
        for mode, path, backdrop_rgb in (
            ("dark", TOKENS_DARK, (0.086, 0.086, 0.086)),
            # Light mode tested over worst-case pure black wallpaper behind translucent glass!
            ("light", TOKENS_LIGHT, (0.0, 0.0, 0.0)),
        ):
            tok = _parse_tokens(path)
            bg = _composite(_to_rgba(tok["kanso_bg"]), backdrop_rgb)
            fg = _to_rgba(tok["kanso_fg"])[:3]
            fg_muted = _to_rgba(tok["kanso_fg_muted"])[:3]
            accent = _to_rgba(tok["kanso_accent"])[:3]
            accent_fg = _to_rgba(tok["kanso_accent_fg"])[:3]
            accent_text = _to_rgba(tok["kanso_accent_text"])[:3]
            urgent = _to_rgba(tok["kanso_urgent"])[:3]
            close_hover = _to_rgba(tok["kanso_close_hover"])[:3]
            close_pressed = _to_rgba(tok["kanso_close_pressed"])[:3]
            close_fg = _to_rgba(tok["kanso_close_fg"])[:3]

            self.assertGreaterEqual(_contrast_ratio(fg, bg), 7.0, f"{mode}: kanso_fg on kanso_bg")
            self.assertGreaterEqual(_contrast_ratio(fg_muted, bg), 4.5, f"{mode}: kanso_fg_muted on kanso_bg")
            self.assertGreaterEqual(
                _contrast_ratio(accent_fg, accent), 4.5, f"{mode}: kanso_accent_fg on kanso_accent"
            )
            self.assertGreaterEqual(
                _contrast_ratio(accent_text, bg), 4.5, f"{mode}: kanso_accent_text on kanso_bg"
            )
            self.assertGreaterEqual(_contrast_ratio(urgent, bg), 4.5, f"{mode}: kanso_urgent on kanso_bg")
            self.assertGreaterEqual(
                _contrast_ratio(close_fg, close_hover), 4.5, f"{mode}: kanso_close_fg on kanso_close_hover"
            )
            self.assertGreaterEqual(
                _contrast_ratio(close_fg, close_pressed), 4.5, f"{mode}: kanso_close_fg on kanso_close_pressed"
            )

    def test_kvantum_light_tooltip_svg_has_zero_dark_fills(self) -> None:
        svg = REPO_ROOT / "configs/kvantum/KansoAcrylicLight/KansoAcrylicLight.svg"
        root = ET.fromstring(svg.read_text(encoding="utf-8"))
        for elem in root.iter():
            eid = elem.attrib.get("id", "")
            if eid.startswith("tooltip-"):
                snippet = ET.tostring(elem, encoding="unicode")
                self.assertNotIn("#0a0a0a", snippet, f"Light Kvantum SVG {eid} still contains dark #0a0a0a")


if __name__ == "__main__":
    unittest.main()
