#!/usr/bin/env python3
"""Unit tests for Kanso OS system-wide GSettings override (50-kanso.gschema.override)."""

from __future__ import annotations

import configparser
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
OVERRIDE_PATH = REPO_ROOT / "configs" / "glib-2.0" / "schemas" / "50-kanso.gschema.override"
GTK3_INI = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "settings.ini"
GTK4_INI = REPO_ROOT / "configs" / "skel" / ".config" / "gtk-4.0" / "settings.ini"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
PKGBUILD_PATH = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
SYSTEM_SCHEMAS_DIR = Path("/usr/share/glib-2.0/schemas")


def _strip_gvariant_str(raw: str) -> str:
    val = raw.strip()
    if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
        return val[1:-1]
    return val


class TestGSchemaOverride(unittest.TestCase):
    def _load_override(self) -> configparser.ConfigParser:
        self.assertTrue(OVERRIDE_PATH.is_file(), f"Missing {OVERRIDE_PATH}")
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(OVERRIDE_PATH, encoding="utf-8")
        return parser

    def test_button_layout_matches_gtk_and_pixdecor(self) -> None:
        override = self._load_override()
        raw_layout = override.get("org.gnome.desktop.wm.preferences", "button-layout")
        self.assertTrue(
            raw_layout.startswith("'") and raw_layout.endswith("'"),
            f"GVariant string must be single-quoted, got: {raw_layout}",
        )
        layout = _strip_gvariant_str(raw_layout)
        self.assertEqual(layout, ":minimize,maximize,close")

        for gtk_path in (GTK3_INI, GTK4_INI):
            gtk = configparser.ConfigParser(interpolation=None)
            gtk.read(gtk_path, encoding="utf-8")
            self.assertEqual(gtk.get("Settings", "gtk-decoration-layout"), layout)

        wf = configparser.ConfigParser(interpolation=None, strict=False)
        wf.read(WAYFIRE_INI, encoding="utf-8")
        self.assertEqual(wf.get("pixdecor", "button_layout"), layout)

    def test_interface_defaults_stay_synced_with_gtk_settings(self) -> None:
        override = self._load_override()
        gtk = configparser.ConfigParser(interpolation=None)
        gtk.read(GTK3_INI, encoding="utf-8")

        iface = override["org.gnome.desktop.interface"]
        self.assertEqual(_strip_gvariant_str(iface["color-scheme"]), "prefer-dark")
        self.assertEqual(_strip_gvariant_str(iface["accent-color"]), "slate")
        self.assertEqual(_strip_gvariant_str(iface["gtk-theme"]), gtk.get("Settings", "gtk-theme-name"))
        self.assertEqual(gtk.get("Settings", "gtk-application-prefer-dark-theme"), "0")
        self.assertEqual(_strip_gvariant_str(iface["icon-theme"]), gtk.get("Settings", "gtk-icon-theme-name"))
        self.assertEqual(_strip_gvariant_str(iface["cursor-theme"]), gtk.get("Settings", "gtk-cursor-theme-name"))
        self.assertEqual(iface["cursor-size"].strip(), gtk.get("Settings", "gtk-cursor-theme-size"))
        self.assertEqual(_strip_gvariant_str(iface["font-name"]), gtk.get("Settings", "gtk-font-name"))
        self.assertEqual(iface["gtk-enable-primary-paste"].strip(), "false")
        self.assertEqual(gtk.get("Settings", "gtk-enable-primary-paste"), "0")

    def test_pkgbuild_installs_gschema_override(self) -> None:
        text = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("glib-2.0/schemas/50-kanso.gschema.override", text)
        self.assertIn("/usr/share/glib-2.0/schemas/50-kanso.gschema.override", text)

    def test_glib_compile_schemas_strict_resolves_defaults(self) -> None:
        compiler = shutil.which("glib-compile-schemas")
        gsettings = shutil.which("gsettings")
        required_xmls = (
            SYSTEM_SCHEMAS_DIR / "org.gnome.desktop.enums.xml",
            SYSTEM_SCHEMAS_DIR / "org.gnome.desktop.wm.preferences.gschema.xml",
            SYSTEM_SCHEMAS_DIR / "org.gnome.desktop.interface.gschema.xml",
        )
        if not compiler or not gsettings or not all(p.is_file() for p in required_xmls):
            self.skipTest("glib-compile-schemas or gsettings-desktop-schemas not available on host")

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            for xml in required_xmls:
                shutil.copy2(xml, tmp_dir / xml.name)
            shutil.copy2(OVERRIDE_PATH, tmp_dir / OVERRIDE_PATH.name)

            proc = subprocess.run(
                [compiler, "--strict", str(tmp_dir)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)

            env = dict(os.environ)
            env["GSETTINGS_SCHEMA_DIR"] = str(tmp_dir)
            env["GSETTINGS_BACKEND"] = "memory"

            for schema, key, expected in (
                ("org.gnome.desktop.wm.preferences", "button-layout", "':minimize,maximize,close'"),
                ("org.gnome.desktop.interface", "cursor-theme", "'phinger-cursors-dark'"),
                ("org.gnome.desktop.interface", "color-scheme", "'prefer-dark'"),
                ("org.gnome.desktop.interface", "cursor-size", "20"),
                ("org.gnome.desktop.interface", "gtk-enable-primary-paste", "false"),
            ):
                res = subprocess.run(
                    [gsettings, "get", schema, key],
                    capture_output=True,
                    text=True,
                    env=env,
                    check=False,
                )
                self.assertEqual(res.returncode, 0, msg=res.stderr)
                self.assertEqual(res.stdout.strip(), expected)


if __name__ == "__main__":
    unittest.main()
