#!/usr/bin/env python3
"""Regression tests for the one-time Kanso user config migrations."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
MIGRATE = REPO_ROOT / "configs" / "lib" / "kanso-migrate-user-config.py"
SKEL_WAYFIRE = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
SKEL_CONFIG = REPO_ROOT / "configs" / "skel" / ".config"
TEMPLATES_SRC = REPO_ROOT / "configs" / "templates"
KVANTUM_SHARE = REPO_ROOT / "configs" / "kvantum"
PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
KANSO_SESSION = REPO_ROOT / "configs" / "bin" / "kanso-session"


def _load_migrate_module():
    spec = importlib.util.spec_from_file_location("kanso_migrate_user_config", MIGRATE)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod

NEW_CLOSE = b"close_top_view = <super> KEY_Q | <alt> KEY_F4\n"
OLD_CLOSE = b"close_top_view = <super> KEY_Q\n"
NEW_KILL = b"binding_kill_app = <super> <shift> KEY_Q\n"
OLD_KILL = b"binding_kill_app = <alt> KEY_F4\n"


def _old_default_config() -> bytes:
    """Current skel with only the two binding values reverted to the N-1 defaults."""
    data = SKEL_WAYFIRE.read_bytes()
    assert data.count(NEW_CLOSE) == 1 and data.count(NEW_KILL) == 1
    return data.replace(NEW_CLOSE, OLD_CLOSE).replace(NEW_KILL, OLD_KILL)


class TestUserConfigMigration(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.home = Path(self._tmp.name) / "home"
        self.config = self.home / ".config"
        self.state = self.home / ".local" / "state"
        self.config.mkdir(parents=True)
        self.ini = self.config / "wayfire.ini"
        self.marker = self.state / "kanso" / "migrations" / "wayfire-altf4-close.done"

    def _run(self, *args: str) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        env.update({"HOME": str(self.home)})
        env.pop("XDG_CONFIG_HOME", None)
        env.pop("XDG_STATE_HOME", None)
        proc = subprocess.run(
            [sys.executable, str(MIGRATE), *args],
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=30,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        return proc

    def test_old_defaults_are_migrated_to_current_skel_byte_for_byte(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self.ini.chmod(0o600)
        proc = self._run()
        self.assertEqual(self.ini.read_bytes(), SKEL_WAYFIRE.read_bytes())
        self.assertEqual(self.ini.stat().st_mode & 0o777, 0o600)
        self.assertTrue(self.marker.exists())
        self.assertIn("binding_kill_app", proc.stdout)
        self.assertIn("close_top_view", proc.stdout)
        self.assertEqual(list(self.config.glob(".wayfire.ini.*")), [])

    def test_remove_launch_feedback_preserves_plugin_order_and_custom_lists(self) -> None:
        migrate = _load_migrate_module().remove_wayfire_launch_feedback
        skel = SKEL_WAYFIRE.read_bytes()
        self.assertNotIn(b"kanso-launch-feedback", skel)
        previous = skel.replace(b"  move \\\n", b"  kanso-launch-feedback \\\n  move \\\n")
        self.assertNotEqual(previous, skel)
        self.assertEqual(migrate(previous)[0], skel)
        self.assertEqual(migrate(skel), (skel, []))
        for old, new in [
            (b"ipc-rules kanso-launch-feedback custom", b"ipc-rules custom"),
            (b"kanso-launch-feedback custom ipc", b"custom ipc"),
            (b"custom ipc kanso-launch-feedback", b"custom ipc"),
            (b"custom \\\r\n  ipc kanso-launch-feedback \\\r\n  move", b"custom \\\r\n  ipc \\\r\n  move"),
            (b"custom \\\r\n  kanso-launch-feedback", b"custom"),
            (b"custom kanso-launch-feedback-test # kanso-launch-feedback",
             b"custom kanso-launch-feedback-test # kanso-launch-feedback"),
        ]:
            prefix = b"[core]\r\nplugins=  "
            suffix = b"\r\n[other]\r\nplugins = kanso-launch-feedback\r\n"
            self.assertEqual(migrate(prefix + old + suffix)[0], prefix + new + suffix)
        # Installed systems have already completed the original enabling migration.
        self.marker.parent.mkdir(parents=True)
        self.marker.with_name("wayfire-launch-feedback.done").write_text("1\n")
        self.ini.write_bytes(previous)
        self.assertIn("remove launch feedback plugin", self._run("--dry-run").stdout)
        self.assertEqual(self.ini.read_bytes(), previous)
        self._run()
        self.assertEqual(self.ini.read_bytes(), skel)
        self._run()
        self.assertEqual(self.ini.read_bytes(), skel)

    def test_flyout_motion_migrates_default_once_and_preserves_custom_filters(self) -> None:
        skel = SKEL_WAYFIRE.read_bytes()
        old = skel.replace(b' & !(app_id is "kanso-extruded-flyout")', b'')
        self.assertNotEqual(old, skel)
        self.ini.write_bytes(old)
        self.assertIn("fade_enabled_for", self._run("--dry-run").stdout)
        self.assertEqual(self.ini.read_bytes(), old)
        self._run()
        self.assertEqual(self.ini.read_bytes(), skel)
        self.ini.write_bytes(old)
        self._run()
        self.assertEqual(self.ini.read_bytes(), old)
        (self.marker.parent / "wayfire-taskbar-flyouts.done").unlink()
        custom = old.replace(b'type equals "overlay"', b'type equals "panel"')
        self.ini.write_bytes(custom)
        self._run()
        self.assertEqual(self.ini.read_bytes(), custom)

    def test_custom_values_are_left_untouched(self) -> None:
        original = (
            b"[core]\nplugins = command\nclose_top_view = <super> KEY_W\n\n"
            b"[command]\nbinding_kill_app = <ctrl> <alt> KEY_K\ncommand_kill_app = kanso-kill-app\n"
        )
        self.ini.write_bytes(original)
        self._run()
        self.assertEqual(self.ini.read_bytes(), original)
        self.assertTrue(self.marker.exists())

    def test_media_overlay_import_respects_wayfire_assignments(self) -> None:
        migrate = _load_migrate_module().migrate_media_overlay
        old = (b"[command]\ncommand_launcher = kanso-launcher toggle\n"
               b"binding_42 = <ctrl> KEY_F2\ncommand_42 = kanso-media toggle\n"
               b"command_media_record = my-recorder\nbinding_media_record = none\n"
               b"[demo]\ncustom = KEY_Y | <alt> \\\n <super> KEY_G\n")
        result, changes = migrate(old, SKEL_WAYFIRE)
        self.assertEqual(len(changes), 1)
        self.assertIn(b"command_media_mic = kanso-media mic-mute", result)
        self.assertNotIn(b"binding_media_overlay", result)
        self.assertNotIn(b"binding_media_save", result)
        self.assertIn(b"binding_media_record = none", result)
        self.assertEqual(migrate(result, SKEL_WAYFIRE), (result, []))

    def test_media_overlay_upgrades_stock_filters_only(self) -> None:
        migrate = _load_migrate_module().migrate_media_overlay
        skel = SKEL_WAYFIRE.read_bytes()
        old = skel.replace(b"  kanso-media-performance \\\n", b"")
        for name in (b"kanso-media", b"kanso-media-performance", b"kanso-media-backdrop",
                     b"kanso-media-shade", b"kanso-media-recording"):
            old = old.replace(b' & !(app_id is "' + name + b'")', b"")
            old = old.replace(b' | app_id is "' + name + b'"', b"")
        self.assertNotEqual(old, skel)
        self.assertEqual(migrate(old, SKEL_WAYFIRE)[0], skel)
        legacy = old.replace(b'"kanso-extruded-tooltip") & !(app_id is "kanso-extruded-overflow"',
                             b'"kanso-extruded-tooltip" | app_id is "kanso-extruded-overflow"')
        legacy = legacy.replace(b' | app_id is "hyprlock"', b' | app_id is "swaync" | app_id is "hyprlock"')
        upgraded, changes = migrate(legacy, SKEL_WAYFIRE)
        self.assertEqual(len(changes), 4)
        self.assertIn(b'app_id is "swaync"', upgraded)
        self.assertEqual(migrate(upgraded, SKEL_WAYFIRE), (upgraded, []))
        custom = old.replace(b'type equals "overlay"', b'type equals "panel"')
        self.assertIn(b'type equals "panel"', migrate(custom, SKEL_WAYFIRE)[0])
        self.assertEqual(migrate(skel, SKEL_WAYFIRE), (skel, []))

    def test_media_shade_migrates_previous_filters_only_once(self) -> None:
        migrate = _load_migrate_module().migrate_media_shade
        stock = SKEL_WAYFIRE.read_bytes()
        old = stock.replace(b' & !(app_id is "kanso-media-shade")', b'')
        old = old.replace(b' | app_id is "kanso-media-shade"', b'')
        self.assertNotEqual(old, stock)
        self.assertEqual(migrate(old)[0], stock)
        self.assertEqual(migrate(stock), (stock, []))
        custom = b"[animate]\nfade_enabled_for = none\n"
        self.assertEqual(migrate(custom), (custom, []))

    def test_media_recording_migrates_previous_filters_only_once(self) -> None:
        migrate = _load_migrate_module().migrate_media_recording
        stock = SKEL_WAYFIRE.read_bytes()
        old = stock.replace(b' & !(app_id is "kanso-media-recording")', b'')
        old = old.replace(b' | app_id is "kanso-media-recording"', b'')
        self.assertNotEqual(old, stock)
        self.assertEqual(migrate(old)[0], stock)
        self.assertEqual(migrate(stock), (stock, []))
        custom = b"[animate]\nfade_enabled_for = none\n"
        self.assertEqual(migrate(custom), (custom, []))

    def test_media_overlay_preserves_custom_plugin_lists(self) -> None:
        migrate = _load_migrate_module().migrate_media_overlay
        stock = SKEL_WAYFIRE.read_bytes().replace(b"\\\n", b" ")
        flat = stock.replace(b"kanso-media-performance", b"")
        self.assertIn(b"ipc-rules kanso-media-performance", migrate(flat, SKEL_WAYFIRE)[0])
        custom = flat.replace(b"ipc-rules", b"ipc-rules custom")
        self.assertEqual(migrate(custom, SKEL_WAYFIRE), (custom, []))

    def test_close_binding_not_extended_when_alt_f4_still_bound_elsewhere(self) -> None:
        original = (
            b"[core]\nclose_top_view = <super> KEY_Q\n\n"
            b"[command]\nbinding_kill_app = <alt> KEY_F4 | <super> KEY_K\ncommand_kill_app = kanso-kill-app\n"
        )
        self.ini.write_bytes(original)
        self._run()
        self.assertEqual(self.ini.read_bytes(), original)

    def test_whitespace_crlf_and_other_sections_are_preserved(self) -> None:
        original = (
            b"# my config\r\n[core]\r\nclose_top_view   =   <super>  KEY_Q  \r\nvwidth = 2\r\n\r\n"
            b"[other]\r\nclose_top_view = <super> KEY_Q\r\n"
            b"[command]\r\nbinding_kill_app=<alt> KEY_F4\r\ncommand_kill_app = kanso-kill-app"
        )
        self.ini.write_bytes(original)
        self._run()
        expected = (
            b"# my config\r\n[core]\r\nclose_top_view   =   <super> KEY_Q | <alt> KEY_F4  \r\nvwidth = 2\r\n\r\n"
            b"[other]\r\nclose_top_view = <super> KEY_Q\r\n"
            b"[command]\r\nbinding_kill_app=<super> <shift> KEY_Q\r\ncommand_kill_app = kanso-kill-app"
        )
        self.assertEqual(self.ini.read_bytes(), expected)

    def test_second_run_is_idempotent(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self._run()
        first = self.ini.read_bytes()
        first_mtime = self.ini.stat().st_mtime_ns
        proc = self._run()
        self.assertEqual(self.ini.read_bytes(), first)
        self.assertEqual(self.ini.stat().st_mtime_ns, first_mtime)
        self.assertEqual(proc.stdout, "")
        # Even without the marker, already-migrated values are stable.
        self.marker.unlink()
        self._run()
        self.assertEqual(self.ini.read_bytes(), first)

    def test_marker_prevents_remigrating_a_deliberate_revert(self) -> None:
        self.ini.write_bytes(_old_default_config())
        self._run()
        self.ini.write_bytes(_old_default_config())
        self._run()
        self.assertEqual(self.ini.read_bytes(), _old_default_config())

    def test_missing_file_is_a_noop(self) -> None:
        proc = self._run()
        self.assertFalse(self.ini.exists())
        self.assertFalse(self.marker.exists())
        self.assertEqual(proc.stdout, "")

    def test_symlinked_config_keeps_link_and_updates_target(self) -> None:
        dotfiles = self.home / "dotfiles"
        dotfiles.mkdir()
        target = dotfiles / "wayfire.ini"
        target.write_bytes(_old_default_config())
        self.ini.symlink_to(target)
        self._run()
        self.assertTrue(self.ini.is_symlink())
        self.assertEqual(target.read_bytes(), SKEL_WAYFIRE.read_bytes())
        self.assertEqual(list(dotfiles.glob(".wayfire.ini.*")), [])

    def test_dry_run_does_not_write(self) -> None:
        self.ini.write_bytes(_old_default_config())
        proc = self._run("--dry-run")
        self.assertIn("[DRY-RUN]", proc.stdout)
        self.assertEqual(self.ini.read_bytes(), _old_default_config())
        self.assertFalse(self.marker.exists())

    def test_packaged_and_wired_into_user_session_only(self) -> None:
        self.assertTrue(os.access(MIGRATE, os.X_OK))
        self.assertIn('"${src}/lib/kanso-migrate-user-config.py"', PKGBUILD.read_text(encoding="utf-8"))
        session = KANSO_SESSION.read_text(encoding="utf-8")
        greeter_gate = session.index('if [[ "${_is_greeter}" -eq 0 ]]; then')
        call = session.index("/usr/lib/kanso/kanso-migrate-user-config.py --quiet")
        self.assertLess(greeter_gate, call)
        self.assertLess(call, session.index("/usr/bin/wayfire"))

    def test_file_chooser_updates_only_the_old_route_once(self) -> None:
        path = self.config / "xdg-desktop-portal" / "portals.conf"
        path.parent.mkdir()
        target = self.home / "dotfile"
        path.symlink_to(target)
        original = (
            b"# custom desktop\r\n[preferred]\r\ndefault=other\r\n"
            b"org.freedesktop.impl.portal.FileChooser = gtk  \r\n"
            b"org.freedesktop.impl.portal.ScreenCast=custom\r\n"
            b"[other]\r\norg.freedesktop.impl.portal.FileChooser=gtk"
        )
        target.write_bytes(original)
        target.chmod(0o600)
        self.assertIn("kanso;gtk", self._run("--dry-run").stdout)
        self.assertEqual(target.read_bytes(), original)
        self.assertEqual(self._run("--quiet").stdout, "")
        self.assertTrue(path.is_symlink())
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)
        self.assertEqual(target.read_bytes(), original.replace(b" = gtk", b" = kanso;gtk"))
        target.write_bytes(original)
        self._run()
        self.assertEqual(target.read_bytes(), original)

    def test_file_chooser_keeps_custom_routes_and_deliberate_omissions(self) -> None:
        mod = _load_migrate_module()
        path = self.config / "xdg-desktop-portal" / "portals.conf"
        path.parent.mkdir()
        for index, value in enumerate((b"none", b"gtk;custom", b"custom", b"kanso;gtk", None)):
            with self.subTest(value=value):
                original = b"[preferred]\ndefault=custom\n"
                if value:
                    original += b"org.freedesktop.impl.portal.FileChooser=" + value
                path.write_bytes(original)
                mod.run_file_chooser_migration(self.config, self.state / str(index), False, False)
                self.assertEqual(path.read_bytes(), original)

    def test_missing_portals_file_uses_system_defaults_and_allows_later_opt_out(self) -> None:
        path = self.config / "xdg-desktop-portal" / "portals.conf"
        self._run()
        self.assertFalse(path.exists())
        path.parent.mkdir()
        override = b"[preferred]\norg.freedesktop.impl.portal.FileChooser=gtk\n"
        path.write_bytes(override)
        self._run()
        self.assertEqual(path.read_bytes(), override)

    def test_floating_menus_migrate_once_without_resetting_user_choices(self):
        migrate = _load_migrate_module().run_floating_menu_migration
        theme = self.config / "kanso"
        theme.mkdir()
        stock = SKEL_CONFIG / "kanso"
        extra = ".custom { color: red; }\n"
        base = (stock / "extruded.css").read_text().split("/* Floating command menus.")[0]
        (theme / "extruded.css").write_text(base + extra)
        (theme / "geometry.css").write_text(
            "/* Generated by kanso-settings */\npopover.background,\n.csd popover.background,\n"
            "menu { border-radius: 7px; }\n")
        custom = "@define-color kanso_bg_popover rgba(10, 20, 30, 0.33);\n"
        (theme / "tokens-dark.css").write_text(custom)
        old = "popover.menu > contents {\n    padding: 4px;\n}\n\n/* adw-gtk3 adds"
        (theme / "gtk-4.0.css").write_text(old + " */\n" + extra)
        (theme / "gtk-3.0.css").write_text(".csd popover.background,\n" + extra + "/* Snug (C) */")
        bar = self.config / "sfwbar/sfwbar.config"
        bar.parent.mkdir()
        bar.write_text("menu#taskbar_menu:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n}\n" + extra)
        qt = self.config / "Kvantum/KansoAcrylicDark/KansoAcrylicDark.kvconfig"
        qt.parent.mkdir(parents=True)
        qt.write_text("[%General]\nreduce_menu_opacity=23\n")
        migrate(self.config, self.state, True, True, SKEL_CONFIG)
        self.assertEqual((theme / "extruded.css").read_text(), base + extra)
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        self.assertIn("0 8px 18px @kanso_shadow", (theme / "extruded.css").read_text())
        self.assertIn(extra, (theme / "extruded.css").read_text())
        self.assertIn("window.popup:not(.kanso-extruded-shell) decoration,", (theme / "geometry.css").read_text())
        self.assertIn("border-radius: 7px", (theme / "geometry.css").read_text())
        self.assertTrue((theme / "tokens-dark.css").read_text().startswith(custom + "@define-color kanso_bg_menu "))
        self.assertIn("@kanso_bg_menu", (theme / "gtk-4.0.css").read_text())
        self.assertIn(extra, (theme / "gtk-3.0.css").read_text())
        self.assertIn("@kanso_bg_menu", bar.read_text())
        self.assertTrue(bar.read_text().endswith(extra))
        self.assertIn("reduce_menu_opacity=23", qt.read_text())
        (theme / "extruded.css").write_text(extra)
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        self.assertEqual((theme / "extruded.css").read_text(), extra)

    def test_scrollbar_upgrade_keeps_user_palette_and_custom_scrollbars(self):
        migrate = _load_migrate_module().run_scrollbar_migration
        previous = ("[%General]\ntransient_scrollbar=true\nscroll_width=10\nscroll_min_extent=36\n"
                    "[GeneralColors]\nhighlight.color=#abcdef\n")
        paths = []
        for mode in ("Dark", "Light"):
            name = f"KansoAcrylic{mode}"
            folder = self.config / "Kvantum" / name
            folder.mkdir(parents=True)
            path = folder / f"{name}.kvconfig"
            paths.append(path)
            path.write_text(previous)
            svg = folder / f"{name}.svg"
            stock = KVANTUM_SHARE / name / svg.name
            if mode == "Dark":
                svg.symlink_to(stock)
            else:
                svg.write_bytes(stock.read_bytes().split(b"  <!-- Kvantum rotates")[0] + b"</svg>\n")
        migrate(self.config, self.state, True, True, KVANTUM_SHARE)
        self.assertTrue(all(path.read_text() == previous for path in paths))
        migrate(self.config, self.state, False, True, KVANTUM_SHARE)
        for path in paths:
            self.assertIn("scroll_width=14", path.read_text())
            self.assertIn("highlight.color=#abcdef", path.read_text())
            self.assertIn("frame.element=kansoscroll", path.read_text())
            self.assertIn("kansoscroll-normal", path.with_suffix(".svg").read_text())
        paths[0].write_text(previous)
        migrate(self.config, self.state, False, True, KVANTUM_SHARE)
        self.assertEqual(paths[0].read_text(), previous)
        paths[0].write_text(previous.replace("width=10", "width=18"))
        paths[1].write_text(previous)
        paths[1].with_suffix(".svg").write_text("<svg/>")
        migrate(self.config, self.state / "custom", False, True, KVANTUM_SHARE)
        self.assertIn("scroll_width=18", paths[0].read_text())
        self.assertEqual(paths[1].read_text(), previous)
        self.assertEqual(paths[1].with_suffix(".svg").read_text(), "<svg/>")

    def test_thunar_selection_migrates_only_generated_colors_once(self):
        migrate = _load_migrate_module().run_thunar_selection_migration
        theme = self.config / "kanso"
        theme.mkdir()
        custom = (
            "@define-color kanso_accent #3db5bb;\n"
            "@define-color kanso_thunar_selected_hover_bg rgba(61, 181, 187, 0.55);\n"
            "@define-color kanso_thunar_selected_bg_backdrop rgba(5, 6, 7, 0.14);\n"
        )
        old = {}
        for mode, selection, hover in (("dark", "0.22", "0.20"), ("light", "0.14", "0.08")):
            path = theme / f"tokens-{mode}.css"
            old[path] = (
                custom
                + f"@define-color kanso_thunar_selected_bg rgba(61, 181, 187, {selection});\n"
                + f"@define-color kanso_thunar_hover_bg rgba(61, 181, 187, {hover});\n"
            )
            path.write_text(old[path])

        migrate(self.config, self.state, True, True, SKEL_CONFIG)
        self.assertEqual({path: path.read_text() for path in old}, old)
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        for path in old:
            stock = (SKEL_CONFIG / "kanso" / path.name).read_text().splitlines(keepends=True)
            expected = "".join(line for line in stock if line.startswith((
                "@define-color kanso_thunar_selected_bg ", "@define-color kanso_thunar_hover_bg ")))
            self.assertEqual(path.read_text(), custom + expected)
            path.write_text(old[path])
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        self.assertEqual({path: path.read_text() for path in old}, old)

    def test_command_menus_keep_overrides_and_custom_shell_radius(self):
        migrate = _load_migrate_module().run_command_menu_migration
        target = self.config / "kanso"
        target.mkdir()
        theme = SKEL_CONFIG / "kanso"
        geometry = (theme / "geometry.css").read_text()
        geometry = geometry.replace("shell_radius=10px", "shell_radius=7px")
        old = geometry.replace("popover.menu modelbutton,\n", "").replace(
            "menuitem {\n    border-radius: 6px;", "menuitem {\n    border-radius: 5px;")
        (target / "geometry.css").write_text(old)
        gtk4 = (theme / "gtk-4.0.css").read_text()
        extra = ".user { padding: 9px; }\n"
        previous = gtk4[:gtk4.index("/* Snug (C)")] + gtk4[gtk4.index("/* Global Kanso minimal static"):]
        (target / "gtk-4.0.css").write_text(previous + extra)
        (target / "gtk-3.0.css").write_text("/* Global Kanso GTK3 context menus */\n" + extra)
        migrate(self.config, self.state, True, True, SKEL_CONFIG)
        self.assertEqual((target / "geometry.css").read_text(), old)
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        self.assertEqual((target / "gtk-4.0.css").read_text(), gtk4 + extra)
        self.assertTrue((target / "gtk-3.0.css").read_text().endswith(extra))
        self.assertIn("menuitem {\n    border-radius: 3px;", (target / "geometry.css").read_text())
        (target / "geometry.css").write_text(old)
        migrate(self.config, self.state, False, True, SKEL_CONFIG)
        self.assertEqual((target / "geometry.css").read_text(), old)

    def test_migrates_legacy_gtk_css_and_settings_to_live_kanso_themes(self) -> None:
        cfg = self.home / ".config"
        (cfg / "gtk-3.0").mkdir(parents=True, exist_ok=True)
        (cfg / "gtk-4.0").mkdir(parents=True, exist_ok=True)
        (cfg / "kanso").mkdir(parents=True, exist_ok=True)

        legacy_gtk3 = (
            '@import url("../kanso/tokens.css");\n'
            '@import url("../kanso/typography.css");\n'
            '@import url("../kanso/extruded.css");\n'
            "window.background { background-color: @kanso_bg; }\n"
        )
        (cfg / "gtk-3.0" / "gtk.css").write_text(legacy_gtk3, encoding="utf-8")
        (cfg / "gtk-4.0" / "gtk.css").write_text(legacy_gtk3, encoding="utf-8")
        legacy_ini = (
            "[Settings]\n"
            "gtk-theme-name=adw-gtk3-dark\n"
            "gtk-application-prefer-dark-theme=1\n"
            "gtk-font-name=Google Sans 10\n"
        )
        (cfg / "gtk-3.0" / "settings.ini").write_text(legacy_ini, encoding="utf-8")
        (cfg / "gtk-4.0" / "settings.ini").write_text(legacy_ini, encoding="utf-8")

        proc = self._run()
        self.assertEqual(proc.returncode, 0, proc.stderr)

        # User gtk.css no longer freezes tokens.css at PRIORITY_USER
        self.assertNotIn('@import url("../kanso/tokens.css")', (cfg / "gtk-3.0" / "gtk.css").read_text(encoding="utf-8"))
        self.assertNotIn('@import url("../kanso/tokens.css")', (cfg / "gtk-4.0" / "gtk.css").read_text(encoding="utf-8"))
        # Overlay CSS exists in ~/.config/kanso/gtk-{3.0,4.0}.css
        self.assertTrue((cfg / "kanso" / "gtk-3.0.css").is_file())
        self.assertTrue((cfg / "kanso" / "gtk-4.0.css").is_file())
        # settings.ini migrated to Kanso-a-dark with prefer-dark=0
        gtk3_ini = (cfg / "gtk-3.0" / "settings.ini").read_text(encoding="utf-8")
        self.assertIn("gtk-theme-name=Kanso-a-dark\n", gtk3_ini)
        self.assertIn("gtk-application-prefer-dark-theme=0\n", gtk3_ini)
        # All 4 theme wrappers installed with two-layer /etc/skel + user token loading
        for tname in ("Kanso-a", "Kanso-a-dark", "Kanso-b", "Kanso-b-dark"):
            gtk3_wrapper = self.home / ".local" / "share" / "themes" / tname / "gtk-3.0" / "gtk.css"
            gtk4_dark = self.home / ".local" / "share" / "themes" / tname / "gtk-4.0" / "gtk-dark.css"
            self.assertTrue(gtk3_wrapper.is_file())
            self.assertTrue(gtk4_dark.is_file())
            self.assertIn("file:///etc/skel/.config/kanso/tokens-", gtk3_wrapper.read_text(encoding="utf-8"))
            self.assertIn("file:///etc/skel/.config/kanso/tokens-dark.css", gtk4_dark.read_text(encoding="utf-8"))
        self.assertTrue((self.state / "kanso" / "migrations" / "gtk-live-theme-overlay.done").is_file())

    def test_dual_mode_v2_sfwbar_surgical_migration_preserves_custom_layout_and_matches_skel(self) -> None:
        mod = _load_migrate_module()

        # Custom vertical left taskbar with custom CSS appended: only legacy #CSS declarations change.
        custom_sfwbar = (
            "#Api2\n"
            "# kanso_custom_flag = true\n"
            "bar {\n"
            '  edge = "left"\n'
            '  size = "44"\n'
            "}\n"
            "#CSS\n"
            "label#clock:hover {\n"
            "  background-color: alpha(@kanso_hover, 0.38);\n"
            "  background-image: none;\n"
            "  border-color: alpha(@kanso_border, 0.38);\n"
            "  box-shadow: inset 2px 0 0 alpha(@kanso_fg_muted, 0.35);\n"
            "}\n"
            "label#clock:active,\n"
            "label#clock.active {\n"
            "  background-color: @kanso_hover;\n"
            "  background-image: none;\n"
            "  border-color: @kanso_border;\n"
            "  box-shadow: inset 2px 0 0 @kanso_fg_muted;\n"
            "}\n"
            "button#taskbar_preview_close:hover {\n"
            "  background-color: rgba(225, 29, 72, 0.94);\n"
            "  color: #ffffff;\n"
            "}\n"
            "/* user custom rule */\n"
            "button#my_custom_btn { color: #123456; }\n"
        ).encode("utf-8")

        migrated, changes = mod.migrate_sfwbar_config_css(custom_sfwbar)
        self.assertTrue(changes)
        text = migrated.decode("utf-8")
        self.assertIn('edge = "left"\n', text)
        self.assertIn("# kanso_custom_flag = true\n", text)
        self.assertIn("button#my_custom_btn { color: #123456; }", text)
        self.assertIn("background-color: @kanso_subtle_hover;", text)
        self.assertIn("border-color: @kanso_subtle_border;", text)
        self.assertIn("box-shadow: inset 2px 0 0 @kanso_border_hi;", text)
        self.assertIn("box-shadow: inset 2px 0 0 @kanso_bar_indicator;", text)
        self.assertIn("background-color: @kanso_close_hover;\n  color: @kanso_close_fg;", text)
        self.assertNotIn("alpha(@kanso_", text)
        # Idempotent second pass
        migrated2, changes2 = mod.migrate_sfwbar_config_css(migrated)
        self.assertEqual(migrated2, migrated)
        self.assertEqual(changes2, [])

    def test_dual_mode_v2_migration_guards_custom_files_and_preserves_symlinks(self) -> None:
        mod = _load_migrate_module()
        cfg = self.config
        state_dir = self.state / "kanso" / "migrations"
        (cfg / "kanso").mkdir(parents=True, exist_ok=True)
        (cfg / "sfwbar").mkdir(parents=True, exist_ok=True)
        (cfg / "foot").mkdir(parents=True, exist_ok=True)
        (cfg / "Kvantum" / "KansoAcrylicLight").mkdir(parents=True, exist_ok=True)

        # 1. Customized gtk-3.0.css keeps user rule while migrating legacy Kanso declarations
        custom_gtk3 = (
            "/* Kanso OS — GTK3 */\n"
            "@define-color kanso_thunar_selected_bg alpha(@kanso_accent, 0.22);\n"
            ".thunar .kanso-pane-tab.active {\n"
            "    background-color: alpha(@kanso_border_hi, 0.58);\n"
            "}\n"
            "/* user override */\n"
            ".my-custom-widget { padding: 9px; }\n"
        )
        (cfg / "kanso" / "gtk-3.0.css").write_text(custom_gtk3, encoding="utf-8")

        # 2. Symlinked sfwbar.config updates target in place and keeps symlink
        dotfiles = self.home / "dotfiles"
        dotfiles.mkdir()
        sfw_target = dotfiles / "sfwbar.config"
        sfw_target.write_text(
            "#Api2\nbar {}\n#CSS\nbox#bar_drop_preview {\n  background-color: alpha(@kanso_accent, 0.24);\n}\n",
            encoding="utf-8",
        )
        (cfg / "sfwbar" / "sfwbar.config").symlink_to(sfw_target)

        # 3. Symlinked Kvantum Light SVG is never overwritten or unlinked
        svg_link_target = dotfiles / "linked.svg"
        svg_link_target.write_text("<svg>linked</svg>\n", encoding="utf-8")
        user_svg = cfg / "Kvantum" / "KansoAcrylicLight" / "KansoAcrylicLight.svg"
        user_svg.symlink_to(svg_link_target)

        # 4. Value-guarded Kvantum kvconfig (one default, one custom)
        kv_cfg = cfg / "Kvantum" / "KansoAcrylicLight" / "KansoAcrylicLight.kvconfig"
        kv_cfg.write_text(
            "[%General]\nreduce_window_opacity=50\nreduce_menu_opacity=25\n\n"
            "[GeneralColors]\ndisabled.text.color=#8a8a8a\n",
            encoding="utf-8",
        )

        # 5. Value-guarded Foot theme-light.ini and tokens-light.css (one custom value preserved)
        foot_light = cfg / "foot" / "theme-light.ini"
        foot_light.write_text("[colors-light]\nalpha=0.50\nbackground=f6f6f6\n", encoding="utf-8")

        tok_light = cfg / "kanso" / "tokens-light.css"
        tok_light.write_text(
            "@define-color kanso_bg           rgba(246, 246, 246, 0.65);\n"
            "@define-color kanso_bg_elevated  rgba(236, 236, 236, 0.35);\n"
            "@define-color kanso_border       rgba(0, 0, 0, 0.11);\n"
            "@define-color kanso_fg_muted     #5c5c5c;\n",
            encoding="utf-8",
        )

        rc = mod.run_dual_mode_material_v2_migration(
            cfg,
            self.home,
            state_dir,
            dry_run=False,
            quiet=True,
            skel_config_dir=SKEL_CONFIG,
            kvantum_share_dir=KVANTUM_SHARE,
        )
        self.assertEqual(rc, 0)
        self.assertTrue((state_dir / "dual-mode-material-v2.done").is_file())

        # gtk-3.0.css migrated surgically & preserved user rule
        gtk3_out = (cfg / "kanso" / "gtk-3.0.css").read_text(encoding="utf-8")
        self.assertIn("background-color: @kanso_tab_selected;", gtk3_out)
        self.assertNotIn("kanso_thunar_selected_bg alpha", gtk3_out)
        self.assertIn(".my-custom-widget { padding: 9px; }", gtk3_out)

        # sfwbar.config symlink preserved & target updated
        self.assertTrue((cfg / "sfwbar" / "sfwbar.config").is_symlink())
        self.assertIn("background-color: @kanso_active;", sfw_target.read_text(encoding="utf-8"))

        # Kvantum Light SVG symlink untouched
        self.assertTrue(user_svg.is_symlink())
        self.assertEqual(svg_link_target.read_text(encoding="utf-8"), "<svg>linked</svg>\n")

        # Kvantum kvconfig upgraded default 50->18 and #8a8a8a->#6e6e6e, kept custom 25
        kv_out = kv_cfg.read_text(encoding="utf-8")
        self.assertIn("reduce_window_opacity=18\n", kv_out)
        self.assertIn("reduce_menu_opacity=25\n", kv_out)
        self.assertIn("disabled.text.color=#6e6e6e\n", kv_out)

        # Foot theme-light upgraded 0.50 -> 0.82
        self.assertIn("alpha=0.82\n", foot_light.read_text(encoding="utf-8"))

        # tokens-light preserved custom 0.65 kanso_bg, upgraded default elevated/border/fg_muted
        tok_out = tok_light.read_text(encoding="utf-8")
        self.assertIn("@define-color kanso_bg           rgba(246, 246, 246, 0.65);", tok_out)
        self.assertIn("@define-color kanso_bg_elevated  rgba(255, 255, 255, 0.55);", tok_out)
        self.assertIn("@define-color kanso_border       rgba(0, 0, 0, 0.16);", tok_out)
        self.assertIn("@define-color kanso_fg_muted     #484848;", tok_out)

    def test_dual_mode_v2_replaces_only_unmodified_kvantum_light_svg_hash(self) -> None:
        mod = _load_migrate_module()
        cfg = self.config
        state_dir = self.state / "kanso" / "migrations"
        kv_dir = cfg / "Kvantum" / "KansoAcrylicLight"
        kv_dir.mkdir(parents=True, exist_ok=True)
        user_svg = kv_dir / "KansoAcrylicLight.svg"

        # Case A: user-customized regular SVG -> left untouched
        custom_bytes = b"<svg>custom user kvantum</svg>\n"
        user_svg.write_bytes(custom_bytes)
        mod.run_dual_mode_material_v2_migration(
            cfg,
            self.home,
            state_dir,
            dry_run=False,
            quiet=True,
            skel_config_dir=SKEL_CONFIG,
            kvantum_share_dir=KVANTUM_SHARE,
        )
        self.assertEqual(user_svg.read_bytes(), custom_bytes)

        # Case B: exact unmodified pre-v2 SVG hash -> replaced cleanly from share SVG
        (state_dir / "dual-mode-material-v2.done").unlink()
        self.assertEqual(len(mod.OLD_KVANTUM_LIGHT_SVG_SHA256), 64)
        share_svg_bytes = (KVANTUM_SHARE / "KansoAcrylicLight" / "KansoAcrylicLight.svg").read_bytes()
        import hashlib

        self.assertNotEqual(hashlib.sha256(share_svg_bytes).hexdigest(), mod.OLD_KVANTUM_LIGHT_SVG_SHA256)
        old_fixture = b'<svg><path style="fill:#0a0a0a" id="tooltip-normal"/></svg>\n'
        user_svg.write_bytes(old_fixture)
        orig_hash = mod.OLD_KVANTUM_LIGHT_SVG_SHA256
        try:
            mod.OLD_KVANTUM_LIGHT_SVG_SHA256 = hashlib.sha256(old_fixture).hexdigest()
            mod.run_dual_mode_material_v2_migration(
                cfg,
                self.home,
                state_dir,
                dry_run=False,
                quiet=True,
                skel_config_dir=SKEL_CONFIG,
                kvantum_share_dir=KVANTUM_SHARE,
            )
        finally:
            mod.OLD_KVANTUM_LIGHT_SVG_SHA256 = orig_hash
        self.assertEqual(user_svg.read_bytes(), share_svg_bytes)

    def test_migrates_legacy_wayfire_blur_opaque_views_from_window_rule(self) -> None:
        (self.config / "kanso").mkdir(parents=True, exist_ok=True)
        (self.config / "kanso" / "theme-state").write_text("light\n", encoding="utf-8")
        legacy_wf = (
            b"[blur]\n"
            b"method = kawase\n"
            b"tint_alpha = 0.00\n\n"
            b"[window-rules]\n"
            b'rule_media_opaque = on created if (app_id contains "mpv" | app_id contains "firefox" | app_id contains "thunar") then set alpha 1.00\n'
        )
        self.ini.write_bytes(legacy_wf)
        proc = self._run()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        migrated = self.ini.read_text(encoding="utf-8")
        self.assertIn(
            'opaque_views = app_id contains "mpv" | app_id contains "firefox" | app_id contains "thunar"\n',
            migrated,
        )
        self.assertIn("opaque_background_color = 0.965 0.965 0.965 1.000\n", migrated)
        self.assertTrue((self.state / "kanso" / "migrations" / "wayfire-blur-opaque-views.done").is_file())
        # Second run is a no-op
        first = self.ini.read_bytes()
        proc2 = self._run()
        self.assertEqual(self.ini.read_bytes(), first)
        self.assertEqual(proc2.stdout, "")

    def test_migrates_legacy_wayfire_media_keys_and_preserves_custom_overrides(self) -> None:
        legacy_wf = (
            b"[command]\n"
            b"binding_launcher = <super>\n"
            b"command_launcher = kanso-launcher toggle\n"
            b"repeatable_binding_vol_up = KEY_VOLUMEUP\n"
            b"command_vol_up = wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+\n"
            b"repeatable_binding_vol_down = KEY_VOLUMEDOWN\n"
            b"command_vol_down = my-custom-vol-down\n"
            b"binding_vol_mute = KEY_MUTE\n"
            b"command_vol_mute = wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle\n"
            b"binding_mic_mute = KEY_MICMUTE\n"
            b"command_mic_mute = wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle\n"
            b"repeatable_binding_bright_up = KEY_BRIGHTNESSUP\n"
            b"command_bright_up = brightnessctl set 5%+\n"
            b"repeatable_binding_bright_down = KEY_BRIGHTNESSDOWN\n"
            b"command_bright_down = brightnessctl set 5%-\n"
            b"binding_my_calc = KEY_CALC\n"
            b"command_my_calc = qalculate-gtk\n"
        )
        self.ini.write_bytes(legacy_wf)
        proc = self._run()
        self.assertEqual(proc.returncode, 0, proc.stderr)
        migrated = self.ini.read_text(encoding="utf-8")

        # Default commands upgraded; custom vol-down preserved.
        self.assertIn("command_vol_up = kanso-media-key vol-up\n", migrated)
        self.assertIn("command_vol_down = my-custom-vol-down\n", migrated)
        self.assertIn("always_binding_vol_mute = KEY_MUTE\n", migrated)
        self.assertIn("command_vol_mute = kanso-media-key vol-mute\n", migrated)
        self.assertIn("always_binding_mic_mute = KEY_MICMUTE\n", migrated)
        self.assertIn("command_mic_mute = kanso-media-key mic-mute\n", migrated)
        self.assertIn("command_bright_up = kanso-media-key bright-up\n", migrated)
        self.assertIn("command_bright_down = kanso-media-key bright-down\n", migrated)

        # Missing media/Fn bindings seeded, while custom KEY_CALC binding was not duplicated.
        self.assertIn("always_binding_media_play_pause = KEY_PLAYPAUSE\n", migrated)
        self.assertIn("command_media_play_pause = kanso-media-key play-pause\n", migrated)
        self.assertIn("always_binding_media_next = KEY_NEXTSONG\n", migrated)
        self.assertIn("binding_browser = KEY_WWW | KEY_HOMEPAGE\n", migrated)
        self.assertIn("binding_my_calc = KEY_CALC\n", migrated)
        self.assertNotIn("binding_calc =", migrated)

        self.assertTrue((self.state / "kanso" / "migrations" / "wayfire-media-keys.done").is_file())
        # Second run is a no-op
        first = self.ini.read_bytes()
        proc2 = self._run()
        self.assertEqual(self.ini.read_bytes(), first)
        self.assertEqual(proc2.stdout, "")

    def test_thunar_templates_seeds_localized_dir_once_and_preserves_user_edits(self) -> None:
        mod = _load_migrate_module()
        state_dir = self.state / "kanso" / "migrations"
        (self.config / "user-dirs.dirs").write_text(
            'XDG_TEMPLATES_DIR="$HOME/Vorlagen"\n',
            encoding="utf-8",
        )

        # Dry-run reports the planned seed without creating directories, files, or markers.
        rc_dry = mod.run_thunar_templates_migration(
            self.config,
            self.home,
            state_dir,
            dry_run=True,
            quiet=True,
            templates_source_dir=TEMPLATES_SRC,
        )
        self.assertEqual(rc_dry, 0)
        self.assertFalse((self.home / "Vorlagen").exists())
        self.assertFalse((state_dir / "thunar-default-templates.done").exists())

        # Real run seeds Text File.txt (0 bytes) into localized XDG_TEMPLATES_DIR.
        rc = mod.run_thunar_templates_migration(
            self.config,
            self.home,
            state_dir,
            dry_run=False,
            quiet=True,
            templates_source_dir=TEMPLATES_SRC,
        )
        self.assertEqual(rc, 0)
        seeded = self.home / "Vorlagen" / "Text File.txt"
        self.assertTrue(seeded.is_file())
        self.assertEqual(seeded.read_bytes(), b"")
        self.assertTrue((state_dir / "thunar-default-templates.done").is_file())

        # If the user deliberately deletes Text File.txt, subsequent logins never restore it.
        seeded.unlink()
        mod.run_thunar_templates_migration(
            self.config,
            self.home,
            state_dir,
            dry_run=False,
            quiet=True,
            templates_source_dir=TEMPLATES_SRC,
        )
        self.assertFalse(seeded.exists())

    def test_thunar_templates_respects_existing_file_and_home_fallback(self) -> None:
        mod = _load_migrate_module()
        state_dir = self.state / "kanso" / "migrations"
        # XDG_TEMPLATES_DIR="$HOME" falls back to ~/Templates just like Thunar.
        (self.config / "user-dirs.dirs").write_text(
            'XDG_TEMPLATES_DIR="$HOME"\n',
            encoding="utf-8",
        )
        templates_dir = self.home / "Templates"
        templates_dir.mkdir()
        existing = templates_dir / "Text File.txt"
        existing.write_bytes(b"custom user header\n")

        rc = mod.run_thunar_templates_migration(
            self.config,
            self.home,
            state_dir,
            dry_run=False,
            quiet=True,
            templates_source_dir=TEMPLATES_SRC,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(existing.read_bytes(), b"custom user header\n")
        self.assertFalse((self.home / "Text File.txt").exists())

        # Escaped quotes and absolute paths parse accurately.
        (self.config / "user-dirs.dirs").write_text(
            'XDG_TEMPLATES_DIR="$HOME/My \\"Custom\\" Templates"\n',
            encoding="utf-8",
        )
        self.assertEqual(
            mod.resolve_xdg_templates_dir(self.config, self.home),
            self.home / 'My "Custom" Templates',
        )

    def test_thunar_colored_sidepane_migration_runs_once_and_respects_reverts(self) -> None:
        mod = _load_migrate_module()
        state_dir = self.state / "kanso" / "migrations"
        thunar_xml = self.config / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml"
        thunar_xml.parent.mkdir(parents=True, exist_ok=True)
        thunar_xml.write_text(
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<channel name="thunar" version="1.0">\n'
            '  <property name="misc-symbolic-icons-in-toolbar" type="bool" value="true"/>\n'
            '  <property name="misc-symbolic-icons-in-sidepane" type="bool" value="true"/>\n'
            '</channel>\n',
            encoding="utf-8",
        )

        # Dry-run leaves thunar.xml untouched and writes no marker.
        rc_dry = mod.run_thunar_colored_sidepane_migration(
            self.config, self.home, state_dir, dry_run=True, quiet=True
        )
        self.assertEqual(rc_dry, 0)
        self.assertIn('name="misc-symbolic-icons-in-sidepane" type="bool" value="true"', thunar_xml.read_text(encoding="utf-8"))
        self.assertFalse((state_dir / "thunar-colored-sidepane.done").exists())

        # Real run switches sidepane to false while leaving toolbar symbolic true.
        rc = mod.run_thunar_colored_sidepane_migration(
            self.config, self.home, state_dir, dry_run=False, quiet=True
        )
        self.assertEqual(rc, 0)
        text = thunar_xml.read_text(encoding="utf-8")
        self.assertIn('name="misc-symbolic-icons-in-toolbar" type="bool" value="true"', text)
        self.assertIn('name="misc-symbolic-icons-in-sidepane" type="bool" value="false"', text)
        self.assertTrue((state_dir / "thunar-colored-sidepane.done").is_file())

        # If the user later switches back to monochrome, subsequent logins respect it.
        thunar_xml.write_text(
            text.replace('value="false"', 'value="true"'),
            encoding="utf-8",
        )
        mod.run_thunar_colored_sidepane_migration(
            self.config, self.home, state_dir, dry_run=False, quiet=True
        )
        self.assertIn('name="misc-symbolic-icons-in-sidepane" type="bool" value="true"', thunar_xml.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
