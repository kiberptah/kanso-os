#!/usr/bin/env python3
"""Tests verifying Thunar's compact protruding smooth-scrolling per-pane tab bar."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
THUNAR_DIR = REPO_ROOT / "packages" / "thunar"
THUNAR_PKGBUILD = THUNAR_DIR / "PKGBUILD"
COMPACT_TABS_PATCH = THUNAR_DIR / "compact-notebook-tabs.patch"
SMOOTH_TABS_PATCH = THUNAR_DIR / "smooth-pane-tabs.patch"
GTK3_CSS = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "gtk-3.0.css"


class TestThunarNativeTabsStyling(unittest.TestCase):
    def test_pkgbuild_uses_upstream_split_view_and_smooth_compact_tabs_patches(self) -> None:
        pkgbuild = THUNAR_PKGBUILD.read_text(encoding="utf-8")
        self.assertFalse((THUNAR_DIR / "header-tabs-split-view.patch").exists())
        self.assertFalse((THUNAR_DIR / "tabs-above-toolbar.patch").exists())

        for patch_path in (COMPACT_TABS_PATCH, SMOOTH_TABS_PATCH):
            self.assertTrue(patch_path.is_file(), f"Missing {patch_path}")
            digest = hashlib.sha256(patch_path.read_bytes()).hexdigest()
            self.assertIn(f"'{patch_path.name}'", pkgbuild)
            self.assertIn(f'patch -Np1 -i "${{srcdir}}/{patch_path.name}"', pkgbuild)
            self.assertIn(f"'{digest}'", pkgbuild)

        smooth_text = SMOOTH_TABS_PATCH.read_text(encoding="utf-8")
        for symbol in (
            "kanso_pane_tab_bar_new",
            "kanso_pane_tab_bar_anim_tick",
            "kanso_pane_tab_bar_scroll_to",
            "kanso_pane_tab_bar_update_arrows",
            "kanso_pane_tab_bar_prev_clicked",
            "kanso_pane_tab_bar_next_clicked",
            "kanso_pane_tab_bar_scroll_event",
            "kanso_pane_tab_bar_drag_tick",
            "kanso_pane_tab_bar_strip_draw",
            "kanso_pane_tab_bar_update_drag_position",
            "gtk_scrolled_window_set_kinetic_scrolling",
            "gtk_scrolled_window_set_capture_button_press",
            "GTK_PHASE_CAPTURE",
            "pending_ensure_active",
            "gtk_widget_add_tick_callback",
            "gdk_frame_clock_get_frame_time",
            "pan-start-symbolic",
            "pan-end-symbolic",
            "kanso-pane-tab-bar",
        ):
            self.assertIn(symbol, smooth_text)

    def test_gtk3_css_styles_non_overlapping_arrows_and_kanso_ui_tabs(self) -> None:
        css = GTK3_CSS.read_text(encoding="utf-8")
        self.assertNotIn(".kanso-thunar-titlebar", css)
        self.assertIn('@import url("thunar-tokens.css");', css)
        palette = GTK3_CSS.with_name("thunar-tokens.css").read_text()
        # Resolve each tab role before checking the exact rendered declarations.
        for role, expression in (
            ("kanso_tab_close_pressed", "alpha(@kanso_accent_fg, 0.22)"),
            ("kanso_tab_close_hover", "alpha(@kanso_accent_fg, 0.12)"),
            ("kanso_tab_drag_shadow", "alpha(@kanso_shadow, 0.70)"),
            ("kanso_tab_shadow_inactive", "alpha(@kanso_shadow, 0.30)"),
            ("kanso_tab_shadow", "alpha(@kanso_shadow, 0.50)"),
            ("kanso_tab_track_shadow", "alpha(@kanso_shadow, 0.45)"),
            ("kanso_tab_drag_face", "alpha(@kanso_tab_selected, 1.40)"),
            ("kanso_tab_satin_face", "alpha(@kanso_tab_selected, 1.25)"),
        ):
            self.assertIn(f"@define-color {role} {expression};", palette)
            self.assertIn(f"@{role};", css)
            css = css.replace(f"@{role};", f"{expression};")
        for snippet in (
            ".thunar .sidebar,\n.thunar .sidebar:backdrop,\n.thunar .shortcuts-pane,\n.thunar .shortcuts-pane:backdrop {",
            "border-top-width: 0;",
            ".thunar .standard-view:not(:drop(active)),\n.thunar .standard-view:backdrop:not(:drop(active)) {",
            "border-top-color: transparent;",
            "background-color: alpha(@kanso_tab_selected, 1.25);",
            ".thunar .kanso-pane-tab-bar {",
            "padding: 4px 6px;",
            "border-bottom: none;",
            "box-shadow: none;",
            ".thunar scrolledwindow.kanso-pane-tab-scroll {",
            "border-radius: 9px;",
            "box-shadow: inset 0 0 0 1px @kanso_subtle_border, inset 0 1px 2px alpha(@kanso_shadow, 0.45);",
            ".thunar .kanso-pane-tab-strip {",
            "padding: 3px;",
            ".thunar .kanso-pane-tab {",
            "min-height: 26px;",
            "min-width: 112px;",
            "border: none;",
            "border-radius: 6px;",
            "transition: none;",
            ".thunar .kanso-pane-tab.active {\n    background-color: @kanso_accent;",
            "box-shadow: inset 0 1px @kanso_top_bevel, 0 1px 2px alpha(@kanso_shadow, 0.50);",
            ".thunar .kanso-pane-tab.active:backdrop {\n    background-color: @kanso_accent;",
            "box-shadow: inset 0 1px @kanso_top_bevel_inactive, 0 1px 1px alpha(@kanso_shadow, 0.30);",
            ".thunar .kanso-pane-tab.dragging,",
            ".thunar .kanso-pane-tab.active.dragging {",
            ".thunar button.kanso-pane-tab-arrow,",
            ".thunar button.kanso-pane-tab-add {",
            ".thunar button.kanso-pane-tab-arrow-prev {",
            "margin-right: 4px;",
            ".thunar button.kanso-pane-tab-arrow-next {",
            "margin-left: 4px;",
            ".thunar toolbar entry,",
            "background-color: @kanso_bg_recessed;",
            "box-shadow: inset 0 2px 3px @kanso_field_shadow, inset 0 -1px @kanso_top_bevel;",
            ".thunar .path-bar,\n.thunar .path-bar.linked {",
            "border-radius: 10px;",
            ".thunar .path-bar.linked > button.location-button:checked,",
            "border-radius: 7px;",
            ".thunar .path-bar.linked > button.location-button:checked:backdrop {",
            ".thunar .path-bar.linked > button.location-button:drop(active) {",
            ".thunar .standard-view treeview.view header {",
            ".thunar .standard-view treeview.view header button,",
            "min-height: 24px;",
            "font-size: 0.9rem;",
            "font-weight: 500;",
            ".thunar .standard-view treeview.view header button.kanso-sorted,",
            ".thunar .standard-view treeview.view header button:active {",
            "background-color: @kanso_pressed;",
            ".thunar .standard-view treeview.view header button image {",
            "color: @kanso_fg_muted;",
        ):
            self.assertIn(snippet, css)

    def test_thunar_pkgbuild_includes_pathbar_truncate_and_details_header_patches(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/thunar/PKGBUILD").read_text(encoding="utf-8")
        for patch_name in (
            "details-view-header-kanso.patch",
            "pathbar-truncate-current.patch",
            "tab-drag-occlude-siblings.patch",
            "location-outside-click-cancel.patch",
            "path-auto-search.patch",
        ):
            patch_path = REPO_ROOT / "packages/thunar" / patch_name
            self.assertIn(f"'{patch_name}'", pkgbuild)
            self.assertIn(f'patch -Np1 -i "${{srcdir}}/{patch_name}"', pkgbuild)
            self.assertTrue(patch_path.is_file())
            self.assertIn(f"'{hashlib.sha256(patch_path.read_bytes()).hexdigest()}'", pkgbuild)
        header_patch = (REPO_ROOT / "packages/thunar/details-view-header-kanso.patch").read_text(encoding="utf-8")
        self.assertIn("kanso-sorted", header_patch)
        self.assertIn("gtk_box_set_child_packing", header_patch)
        pathbar_patch = (REPO_ROOT / "packages/thunar/pathbar-truncate-current.patch").read_text(encoding="utf-8")
        self.assertIn("g_list_find (buttons->list, button)", pathbar_patch)
        self.assertIn("buttons->fake_root_button = NULL", pathbar_patch)
        occlude_patch = (REPO_ROOT / "packages/thunar/tab-drag-occlude-siblings.patch").read_text(encoding="utf-8")
        self.assertIn("kanso_pane_tab_bar_clip_out_top_tab", occlude_patch)
        self.assertIn("CAIRO_FILL_RULE_EVEN_ODD", occlude_patch)
        outside_patch = (REPO_ROOT / "packages/thunar/location-outside-click-cancel.patch").read_text(encoding="utf-8")
        self.assertIn("kanso_window_install_outside_click_cancel", outside_patch)
        self.assertIn("kanso_window_classify_click", outside_patch)
        self.assertIn("gtk_widget_set_focus_on_click (button, FALSE)", outside_patch)
        autosearch_patch = (REPO_ROOT / "packages/thunar/path-auto-search.patch").read_text(encoding="utf-8")
        self.assertIn("kanso_path_entry_should_auto_search", autosearch_patch)
        self.assertIn("thunar_window_start_search_with_query", autosearch_patch)
        self.assertIn("thunar_location_bar_disable_edit_done", autosearch_patch)


if __name__ == "__main__":
    unittest.main()
