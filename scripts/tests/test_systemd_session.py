#!/usr/bin/env python3
"""Regression tests for Kanso OS systemd --user graphical session supervision."""

from __future__ import annotations

import configparser
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
UNIT_DIR = REPO_ROOT / "configs" / "etc" / "systemd" / "user"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
SESSION_BIN = REPO_ROOT / "configs" / "bin" / "kanso-session"
WALLPAPER_HELPER = REPO_ROOT / "configs" / "lib" / "kanso-apply-wallpaper"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
AGENTS_MD = REPO_ROOT / "AGENTS.md"

EXPECTED_SESSION_SERVICES = (
    "kanso-polkit.service",
    "kanso-automount.service",
    "kanso-wallpaper.service",
    "kanso-sfwbar.service",
    "kanso-launcher.service",
    "kanso-switcher.service",
    "kanso-window-menu.service",
    "kanso-volume.service",
    "kanso-calendar.service",
    "kanso-settings.service",
    "kanso-notifications.service",
    "kanso-kanshi.service",
    "kanso-nm-applet.service",
    "kanso-bluetooth.service",
    "kanso-opacity-watcher.service",
    "kanso-swayidle.service",
)


class TestSystemdSessionSupervision(unittest.TestCase):
    def test_kanso_session_target_binds_graphical_session_and_wants_all_daemons(self) -> None:
        target = UNIT_DIR / "kanso-session.target"
        self.assertTrue(target.is_file(), f"missing {target}")
        text = target.read_text(encoding="utf-8")
        self.assertIn("BindsTo=graphical-session.target", text)
        self.assertIn("Wants=graphical-session-pre.target", text)
        self.assertIn("ConditionUser=!@system", text)
        for svc in EXPECTED_SESSION_SERVICES:
            self.assertIn(f"Wants={svc}", text)

    def test_all_session_services_have_crash_recovery_and_process_killmode(self) -> None:
        for svc in EXPECTED_SESSION_SERVICES:
            path = UNIT_DIR / svc
            self.assertTrue(path.is_file(), f"missing unit {path}")
            text = path.read_text(encoding="utf-8")
            self.assertIn("PartOf=graphical-session.target", text, svc)
            self.assertIn("After=graphical-session.target", text, svc)
            self.assertIn("ConditionUser=!@system", text, svc)
            self.assertIn("ConditionEnvironment=WAYLAND_DISPLAY", text, svc)
            self.assertIn("StartLimitIntervalSec=", text, svc)
            self.assertIn("StartLimitBurst=", text, svc)
            self.assertIn("Restart=on-failure", text, svc)
            self.assertIn("RestartSec=1", text, svc)
            self.assertIn("KillMode=process", text, svc)
            self.assertIn("Slice=session.slice", text, svc)

    def test_one_native_bluetooth_agent_and_native_launcher(self) -> None:
        unit = (UNIT_DIR / "kanso-bluetooth.service").read_text(encoding="utf-8")
        self.assertIn("ExecStart=/usr/bin/kanso-settings bluetooth --applet", unit)
        self.assertNotIn("blueman", (UNIT_DIR / "kanso-session.target").read_text(encoding="utf-8"))
        packages = (REPO_ROOT / "archiso/packages.x86_64").read_text(encoding="utf-8").splitlines()
        for package in ("bluez", "bluez-utils", "kanso-settings"):
            self.assertIn(package, packages)
        self.assertNotIn("blueman", packages)
        launcher = REPO_ROOT / "apps/kanso-settings/kanso-bluetooth.desktop"
        self.assertIn("Exec=kanso-settings --page bluetooth", launcher.read_text(encoding="utf-8"))
        self.assertIn(launcher.name, (REPO_ROOT / "packages/kanso-settings/PKGBUILD").read_text(encoding="utf-8"))

    def test_watchers_can_start_before_wayfire_ipc(self) -> None:
        for name in ("sfwbar", "opacity-watcher", "window-menu", "notifications"):
            unit = (UNIT_DIR / f"kanso-{name}.service").read_text(encoding="utf-8")
            self.assertNotIn("ConditionEnvironment=WAYFIRE_SOCKET", unit)

    def test_sfwbar_service_unsets_wayfire_socket(self) -> None:
        text = (UNIT_DIR / "kanso-sfwbar.service").read_text(encoding="utf-8")
        self.assertIn("UnsetEnvironment=WAYFIRE_SOCKET", text)
        self.assertIn("ExecStart=/usr/bin/sfwbar", text)
        self.assertIn("StartLimitIntervalSec=15", text)
        self.assertIn("StartLimitBurst=5", text)

    def test_settings_resets_start_limit_before_restarting_sfwbar(self) -> None:
        helper = (
            REPO_ROOT
            / "apps"
            / "kanso-settings"
            / "crates"
            / "kanso-settings-core"
            / "src"
            / "systemd_user.rs"
        ).read_text(encoding="utf-8")
        taskbar = (
            REPO_ROOT
            / "apps"
            / "kanso-settings"
            / "crates"
            / "kanso-settings-core"
            / "src"
            / "taskbar.rs"
        ).read_text(encoding="utf-8")
        self.assertIn("reset-failed", helper)
        self.assertIn("restart_user_unit_resetting_limit", helper)
        self.assertIn("restart_user_unit_resetting_limit(SFWBAR_SYSTEMD_UNIT)", taskbar)

    def test_wayfire_workarea_handoff_patch_wired(self) -> None:
        pkg = (REPO_ROOT / "packages" / "wayfire" / "PKGBUILD").read_text(encoding="utf-8")
        patch_path = REPO_ROOT / "packages" / "wayfire" / "layer-shell-workarea-handoff.patch"
        self.assertTrue(patch_path.is_file(), f"missing {patch_path}")
        self.assertIn("'layer-shell-workarea-handoff.patch'", pkg)
        self.assertIn('patch -Np1 -i "${srcdir}/layer-shell-workarea-handoff.patch"', pkg)
        patch = patch_path.read_text(encoding="utf-8")
        self.assertIn("workarea_excluding_held", patch)
        self.assertIn("hold_workarea", patch)
        self.assertIn("on_output_pre_remove", patch)

    def test_wallpaper_service_wires_helper_for_boot_and_crash_recovery(self) -> None:
        unit_text = (UNIT_DIR / "kanso-wallpaper.service").read_text(encoding="utf-8")
        self.assertIn("ExecStart=/usr/bin/awww-daemon", unit_text)
        self.assertIn("ExecStartPost=-/usr/lib/kanso/kanso-apply-wallpaper", unit_text)
        self.assertIn("TimeoutStartSec=", unit_text)
        self.assertIn("TimeoutStopSec=", unit_text)
        self.assertTrue(WALLPAPER_HELPER.is_file())
        helper_text = WALLPAPER_HELPER.read_text(encoding="utf-8")
        self.assertTrue(helper_text.startswith("#!/usr/bin/env bash\nset -euo pipefail\n"))
        self.assertIn("awww query", helper_text)
        self.assertIn("awww img", helper_text)
        self.assertIn("MAINPID", helper_text)
        self.assertIn("timeout ", helper_text)

    def test_wayfire_ini_bootstraps_systemd_target_without_duplicate_daemons(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(WAYFIRE_INI, encoding="utf-8")
        self.assertTrue(parser.has_section("autostart"))
        autostart = dict(parser.items("autostart"))
        self.assertEqual(autostart.get("autostart_wf_shell"), "false")
        portal = autostart.get("portal", "")
        self.assertIn("systemctl --user import-environment", portal)
        self.assertIn("WAYLAND_DISPLAY", portal)
        self.assertIn("WAYFIRE_SOCKET", portal)
        self.assertIn("systemctl --user start --no-block kanso-session.target", portal)
        # Ensure migrated daemons are no longer duplicated in [autostart]
        for legacy_key in (
            "panel",
            "launcher",
            "switcher",
            "volume",
            "settings",
            "notifications",
            "wallpaper",
            "polkit",
            "outputs",
            "nm_applet",
            "blueman",
            "opacity_watcher",
            "idle_daemon",
        ):
            self.assertNotIn(legacy_key, autostart)

    def test_kanso_session_tears_down_user_target_on_exit_and_keeps_greeter_exec(self) -> None:
        text = SESSION_BIN.read_text(encoding="utf-8")
        self.assertIn("/etc/greetd/*", text)
        self.assertIn("exec systemd-cat -t kanso-session -- /usr/bin/wayfire", text)
        self.assertIn("systemctl --user stop kanso-session.target graphical-session.target", text)
        self.assertIn("systemctl --user unset-environment", text)
        self.assertIn("trap _cleanup_session EXIT", text)

    def test_desktop_config_pkgbuild_installs_all_session_units_and_helper(self) -> None:
        pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("lib/kanso-apply-wallpaper", pkg)
        self.assertIn("kanso-session.target", pkg)
        for svc in EXPECTED_SESSION_SERVICES:
            self.assertIn(svc, pkg)

    def test_agents_md_mandates_systemd_detached_daemon_restarts(self) -> None:
        text = AGENTS_MD.read_text(encoding="utf-8")
        self.assertIn("systemctl --user restart --no-block kanso-", text)
        self.assertIn("systemd-run --user --collect --no-block --property=KillMode=process", text)
        self.assertIn("t3code-acp-*.scope", text)


if __name__ == "__main__":
    unittest.main()
