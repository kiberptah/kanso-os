#!/usr/bin/env python3
"""Unit tests verifying Kanso OS Wayland window activation patches, overlay sync, and docs."""

from __future__ import annotations

import importlib.util
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent


def _load_sync_module():
    mod_path = REPO_ROOT / "configs" / "lib" / "kanso-sync-desktop-activation.py"
    spec = importlib.util.spec_from_file_location("kanso_sync_desktop_activation", mod_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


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
        self.assertIn("kanso-sync-desktop-activation.py", doc)
        self.assertIn("LD_PRELOAD", doc)

    def test_desktop_activation_overlay_sync_lifecycle_and_user_inplace(self) -> None:
        mod = _load_sync_module()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            flatpak_apps = root / "flatpak-apps"
            sys_apps = root / "sys-apps"
            overlay_apps = root / "state/kanso/desktop-activation/applications"
            user_apps = root / "user-apps"
            for d in (flatpak_apps, sys_apps, user_apps):
                d.mkdir(parents=True)

            # 1. Flatpak Telegram missing StartupNotify, WITH a [Desktop Action quit] section
            (flatpak_apps / "org.telegram.desktop.desktop").write_text(
                "[Desktop Entry]\n"
                "Name=Telegram\n"
                "Type=Application\n"
                "Exec=flatpak run org.telegram.desktop -- %U\n"
                "MimeType=x-scheme-handler/tg;\n"
                "DBusActivatable=true\n\n"
                "[Desktop Action quit]\n"
                "Exec=flatpak run org.telegram.desktop -quit\n"
                "Name=Quit Telegram\n",
                encoding="utf-8",
            )
            # 2. Flatpak qBittorrent with explicit StartupNotify=false (should become true in overlay)
            (flatpak_apps / "org.qbittorrent.qBittorrent.desktop").write_text(
                "[Desktop Entry]\n"
                "Name=qBittorrent\n"
                "Type=Application\n"
                "Exec=qbittorrent %U\n"
                "MimeType=x-scheme-handler/magnet;\n"
                "StartupNotify=false\n",
                encoding="utf-8",
            )
            # 3. System Firefox already has StartupNotify=true (must NOT be copied)
            (sys_apps / "firefox.desktop").write_text(
                "[Desktop Entry]\n"
                "Name=Firefox\n"
                "Type=Application\n"
                "Exec=firefox %u\n"
                "MimeType=text/html;\n"
                "StartupNotify=true\n",
                encoding="utf-8",
            )
            # 4. Terminal app (must NOT be copied)
            (sys_apps / "btop.desktop").write_text(
                "[Desktop Entry]\n"
                "Name=btop\n"
                "Type=Application\n"
                "Exec=btop\n"
                "Terminal=true\n"
                "MimeType=text/plain;\n",
                encoding="utf-8",
            )
            # 5. User-dir self-writing TSupport (missing StartupNotify, executable 0755)
            tsupport = user_apps / "org.telegram.desktop._deadbeef.desktop"
            tsupport.write_text(
                "[Desktop Entry]\n"
                "Name=Telegram\n"
                "Type=Application\n"
                "Exec=/home/test/TSupport/TSupport -- %U\n"
                "MimeType=x-scheme-handler/tg;\n"
                "DBusActivatable=true\n\n"
                "[Desktop Action quit]\n"
                "Exec=/home/test/TSupport/TSupport -quit\n",
                encoding="utf-8",
            )
            os.chmod(tsupport, 0o755)

            # 6. User-dir explicit StartupNotify=false (must be respected untouched in ~/.local)
            user_explicit_false = user_apps / "custom-user.desktop"
            user_explicit_false.write_text(
                "[Desktop Entry]\n"
                "Name=Custom\n"
                "Type=Application\n"
                "Exec=/usr/bin/custom %U\n"
                "MimeType=x-scheme-handler/custom;\n"
                "StartupNotify=false\n",
                encoding="utf-8",
            )

            report1 = mod.sync_desktop_activation(
                source_dirs=[flatpak_apps, sys_apps],
                overlay_apps_dir=overlay_apps,
                user_apps_dir=user_apps,
            )
            self.assertEqual(
                sorted(report1.overlay_written),
                ["org.qbittorrent.qBittorrent.desktop", "org.telegram.desktop.desktop"],
            )
            self.assertEqual(report1.overlay_removed, [])
            self.assertEqual(report1.user_patched, ["org.telegram.desktop._deadbeef.desktop"])

            # Verify StartupNotify=true sits inside [Desktop Entry], NOT under [Desktop Action quit]
            tg_overlay = (overlay_apps / "org.telegram.desktop.desktop").read_text(encoding="utf-8")
            tg_entry, tg_action = tg_overlay.split("[Desktop Action quit]", 1)
            self.assertIn("StartupNotify=true", tg_entry)
            self.assertNotIn("StartupNotify=true", tg_action)

            qbt_overlay = (overlay_apps / "org.qbittorrent.qBittorrent.desktop").read_text(
                encoding="utf-8"
            )
            self.assertIn("StartupNotify=true", qbt_overlay)
            self.assertNotIn("StartupNotify=false", qbt_overlay)
            self.assertFalse((overlay_apps / "firefox.desktop").exists())
            self.assertFalse((overlay_apps / "btop.desktop").exists())

            # Verify TSupport preserved 0755 mode and placed StartupNotify=true in [Desktop Entry]
            ts_text = tsupport.read_text(encoding="utf-8")
            ts_entry, ts_action = ts_text.split("[Desktop Action quit]", 1)
            self.assertIn("StartupNotify=true", ts_entry)
            self.assertNotIn("StartupNotify=true", ts_action)
            self.assertEqual(stat.S_IMODE(tsupport.stat().st_mode), 0o755)
            self.assertIn("StartupNotify=false", user_explicit_false.read_text(encoding="utf-8"))

            # Second run must be a complete no-op (idempotent, no inotify loop)
            report2 = mod.sync_desktop_activation(
                source_dirs=[flatpak_apps, sys_apps],
                overlay_apps_dir=overlay_apps,
                user_apps_dir=user_apps,
            )
            self.assertFalse(report2.changed)

            # Upstream adds StartupNotify=true to Telegram & uninstalls qBittorrent -> both pruned
            (flatpak_apps / "org.telegram.desktop.desktop").write_text(
                "[Desktop Entry]\n"
                "Name=Telegram\n"
                "Type=Application\n"
                "Exec=flatpak run org.telegram.desktop -- %U\n"
                "MimeType=x-scheme-handler/tg;\n"
                "DBusActivatable=true\n"
                "StartupNotify=true\n",
                encoding="utf-8",
            )
            (flatpak_apps / "org.qbittorrent.qBittorrent.desktop").unlink()
            report3 = mod.sync_desktop_activation(
                source_dirs=[flatpak_apps, sys_apps],
                overlay_apps_dir=overlay_apps,
                user_apps_dir=user_apps,
            )
            self.assertEqual(
                sorted(report3.overlay_removed),
                ["org.qbittorrent.qBittorrent.desktop", "org.telegram.desktop.desktop"],
            )
            self.assertFalse((overlay_apps / "org.telegram.desktop.desktop").exists())
            self.assertFalse((overlay_apps / "org.qbittorrent.qBittorrent.desktop").exists())

    def test_xdg_data_dirs_generator_and_packaging_wiring(self) -> None:
        gen = REPO_ROOT / "configs/etc/systemd/user-environment-generators/90-kanso-activation"
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin"),
            "HOME": "/home/demo",
            "XDG_DATA_DIRS": "/home/demo/.local/share/flatpak/exports/share:/var/lib/flatpak/exports/share:/usr/local/share:/usr/share",
        }
        out = subprocess.check_output(["bash", str(gen)], env=env, text=True).strip()
        self.assertEqual(
            out,
            "XDG_DATA_DIRS=/home/demo/.local/state/kanso/desktop-activation:"
            "/home/demo/.local/share/flatpak/exports/share:/var/lib/flatpak/exports/share:/usr/local/share:/usr/share",
        )
        # Running again with overlay already present must not duplicate it
        env["XDG_DATA_DIRS"] = out.split("=", 1)[1]
        out2 = subprocess.check_output(["bash", str(gen)], env=env, text=True).strip()
        self.assertEqual(out2, out)

        pkgbuild = (REPO_ROOT / "packages/kanso-desktop-config/PKGBUILD").read_text(encoding="utf-8")
        install_sh = (
            REPO_ROOT / "packages/kanso-desktop-config/kanso-desktop-config.install"
        ).read_text(encoding="utf-8")
        preset = (REPO_ROOT / "configs/etc/systemd/user-preset/50-kanso.preset").read_text(
            encoding="utf-8"
        )
        self.assertIn("kanso-sync-desktop-activation.py", pkgbuild)
        self.assertIn("z90-kanso-activation.sh", pkgbuild)
        self.assertIn("90-kanso-activation", pkgbuild)
        self.assertIn("kanso-desktop-activation-sync.path", pkgbuild)
        self.assertIn("kanso-desktop-activation-sync.service", pkgbuild)
        self.assertIn("enable kanso-desktop-activation-sync.path", install_sh)
        self.assertIn("enable kanso-desktop-activation-sync.path", preset)

    def test_sfwbar_sni_xdg_activation_patch_wired(self) -> None:
        pkgbuild = (REPO_ROOT / "packages/sfwbar/PKGBUILD").read_text(encoding="utf-8")
        patch = (REPO_ROOT / "packages/sfwbar/sni-xdg-activation.patch").read_text(
            encoding="utf-8"
        )
        self.assertIn("'sni-xdg-activation.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/sni-xdg-activation.patch"', pkgbuild)
        self.assertIn("staging/xdg-activation/xdg-activation-v1", patch)
        self.assertIn("xdg_activation_init", patch)
        self.assertIn("xdg_activation_token_v1_set_serial", patch)
        self.assertIn("ProvideXdgActivationToken", patch)
        self.assertIn("sni_item_call_with_activation", patch)
        self.assertIn("G_DBUS_ERROR_UNKNOWN_METHOD", patch)
        self.assertIn("no_activation_token", patch)
        # Must cover both DBusMenu item clicks and direct SNI tray clicks
        self.assertIn("diff --git a/src/snimenu.c b/src/snimenu.c", patch)
        self.assertIn("diff --git a/src/gui/trayitem.c b/src/gui/trayitem.c", patch)


if __name__ == "__main__":
    unittest.main()
