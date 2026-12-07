#!/usr/bin/env python3
"""Unit tests verifying Kanso OS Wayland window activation patches and docs."""

from __future__ import annotations

import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent


class TestWaylandWindowActivation(unittest.TestCase):
    def test_wayfire_layer_shell_activation_patch_wired(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/wayfire/PKGBUILD").read_text(encoding="utf-8")
        patch = (REPO_ROOT / "packages/wayfire/xdg-activation-layer-shell.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("'xdg-activation-layer-shell.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/xdg-activation-layer-shell.patch"', pkgbuild)
        self.assertIn("allow_layer_shell_without_seat", patch)
        self.assertIn("ZWLR_LAYER_SHELL_V1_LAYER_TOP", patch)
        self.assertIn("ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY", patch)
        self.assertIn("wlr_layer_surface_v1_try_from_wlr_surface", patch)
        self.assertIn("xdg-activation-policy-test", patch)

    def test_xdg_desktop_portal_open_uri_activation_patch_wired(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/xdg-desktop-portal/PKGBUILD").read_text(encoding="utf-8")
        patch = (
            REPO_ROOT / "packages/xdg-desktop-portal/open-uri-activation-token.patch"
        ).read_text(encoding="utf-8")
        arch_patch = (
            REPO_ROOT / "packages/xdg-desktop-portal/allow-no-graphical-session-target.patch"
        ).read_text(encoding="utf-8")
        self.assertIn("pkgname=xdg-desktop-portal", pkgbuild)
        self.assertIn("'allow-no-graphical-session-target.patch'", pkgbuild)
        self.assertIn("'open-uri-activation-token.patch'", pkgbuild)
        self.assertIn("org.freedesktop.Application", patch)
        self.assertIn('"activation-token"', patch)
        self.assertIn('"XDG_ACTIVATION_TOKEN"', patch)
        self.assertIn("G_KEY_FILE_DESKTOP_KEY_STARTUP_NOTIFY", patch)
        self.assertIn("Requires=dbus.service", arch_patch)

    def test_kanso_appimage_defaults_gui_startup_notify_true(self) -> None:
        desktop_rs = (
            REPO_ROOT / "apps/kanso-appimage/crates/kanso-appimage-core/src/desktop.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("} else if !params.embedded.terminal {", desktop_rs)
        self.assertIn('lines.push("StartupNotify=true".to_string());', desktop_rs)

    def test_activation_architecture_doc_records_glib_tradeoff(self) -> None:
        doc = (REPO_ROOT / "docs/wayland-window-activation.md").read_text(encoding="utf-8")
        self.assertIn("glib2", doc)
        self.assertIn("StartupNotify=true", doc)
        self.assertIn("xdg-desktop-portal", doc)
        self.assertIn("allow_layer_shell_without_seat", doc)
        self.assertIn("[core]", doc)
        self.assertIn("[extra]", doc)


if __name__ == "__main__":
    unittest.main()
