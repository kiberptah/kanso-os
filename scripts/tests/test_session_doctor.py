"""Session doctor policy tests. All endpoints and repair commands are private or mocked."""

import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import socket
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
loader = importlib.machinery.SourceFileLoader("doctor", str(ROOT / "configs/bin/kanso-doctor"))
doctor = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
sys.modules[loader.name] = doctor
loader.exec_module(doctor)


class DoctorTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.runtime = Path(temp.name)
        self.doc = self.runtime / "doc"
        self.reply = json.dumps({"type": "ay", "data": [list(os.fsencode(self.doc) + b"\0")]})
        self.unit = {"Id": "kanso-launcher.service", "MainPID": str(os.getpid()), "ActiveState": "active"}

    def test_passive_probe_rejects_stale_dbus_even_with_by_app_directory(self):
        (self.doc / "by-app").mkdir(parents=True)
        with patch.object(doctor, "command", return_value=self.reply) as call:
            check = doctor.portal_check(self.runtime)
            self.assertIn("--auto-start=no", call.call_args.args)
            self.assertEqual((check.status, check.repair), ("error", doctor.PORTAL))

    def test_activate_only_on_explicit_probe_and_verify_device(self):
        for kind, dev, expected in [("fuse.portal", "0:44", "ok"), ("fuse.portal", "0:45", "error"),
                                    ("fuse.other", "0:44", "error")]:
            with patch.object(doctor, "live_session", return_value=True), \
                 patch.object(doctor, "command", return_value=self.reply) as call, \
                 patch.object(doctor, "mount_table", return_value={str(self.doc): (kind, dev)}), \
                 patch.object(doctor, "directory_device", return_value="0:44"):
                check = doctor.portal_check(self.runtime, activate=True)
                self.assertIn("--auto-start=yes", call.call_args.args)
                self.assertEqual(check.status, expected)
                self.assertIsNone(check.repair)

    def test_refuse_activation_on_foreign_bus_with_live_runtime(self):
        runtime = Path(f"/run/user/{os.getuid()}")
        with patch.dict(os.environ, {"DBUS_SESSION_BUS_ADDRESS": "unix:path=/bogus"}), \
             patch.object(doctor, "command") as call:
            self.assertEqual(doctor.portal_check(runtime, activate=True).status, "error")
            call.assert_not_called()

    def test_refuse_activation_after_only_the_client_changes_runtime(self):
        with patch.object(doctor, "command") as call:
            self.assertEqual(doctor.portal_check(self.runtime, activate=True).status, "error")
            call.assert_not_called()

    def test_check_status_and_peer_identity(self):
        path = self.runtime / "kanso-launcher.sock"
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(path))
            server.listen()
            server.settimeout(2)
            requests = []

            def serve():
                for _ in range(2):
                    with server.accept()[0] as client:
                        requests.append(json.loads(client.recv(1024)))
                        client.sendall(b'{"ok":true}\n')

            worker = threading.Thread(target=serve)
            worker.start()
            self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "ok")
            self.unit["MainPID"] = "0"
            unmanaged = doctor.daemon_check(self.runtime, self.unit)
            self.assertEqual(unmanaged.status, "warning")
            self.assertIsNone(unmanaged.repair)
            worker.join(timeout=3)
            self.assertEqual(requests, [{"cmd": "status"}] * 2)

    def test_failed_or_unresponsive_probes_do_not_authorize_unsafe_repairs(self):
        self.assertEqual(doctor.daemon_check(self.runtime, self.unit).repair, self.unit["Id"])
        with patch.object(doctor, "ipc_status", side_effect=TimeoutError()):
            self.assertIsNone(doctor.daemon_check(self.runtime, self.unit).repair)
        for key in ["audio-router", "settings", "calendar", "notifications", "sfwbar"]:
            self.unit.update(Id=f"kanso-{key}.service", ActiveState="failed")
            self.assertIsNone(doctor.daemon_check(self.runtime, self.unit).repair)

    def test_responsive_daemons_must_confirm_their_wayfire_subscription(self):
        for key, field in [("notifications", "state"), ("window-menu", "status"), ("switcher", None)]:
            self.unit["Id"] = f"kanso-{key}.service"
            for state, expected in [("connecting", "warning"), ("syncing", "warning"),
                                    ("ready", "ok"), ("disconnected", "error"),
                                    ("ready", "ok"), ("invalid", "error"), (None, "error")]:
                if field is None:
                    reply = {"ok": True, "wayfire_state": state}
                else:
                    status = {"wayfire_state": state}
                    if key == "window-menu":
                        status["wayfire_connected"] = state == "ready"
                    reply = {"ok": True, field: status}
                with self.subTest(key=key, state=state), \
                     patch.object(doctor, "ipc_status", return_value=(os.getpid(), reply)):
                    check = doctor.daemon_check(self.runtime, self.unit)
                    self.assertEqual((check.status, check.repair), (expected, None))
                    self.assertIn("Wayfire", check.detail)

    def test_window_menu_socket_alone_cannot_confirm_subscription(self):
        self.unit["Id"] = "kanso-window-menu.service"
        for status in [{"wayfire_connected": True}, {"wayfire_state": "ready", "wayfire_connected": False}]:
            with patch.object(doctor, "ipc_status", return_value=(os.getpid(), {"ok": True, "status": status})):
                self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "error")

    def test_wayfire_state_files_follow_managed_pid_and_subscription_transitions(self):
        for key in ("sfwbar", "opacity-watcher"):
            self.unit["Id"] = f"kanso-{key}.service"
            path = self.runtime / f"kanso-{key}-wayfire.json"
            self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "error")
            for state, expected in [("ready", "ok"), ("disconnected", "error"),
                                    ("syncing", "warning"), ("ready", "ok")]:
                path.write_text(json.dumps({"pid": os.getpid(), "state": state}))
                check = doctor.daemon_check(self.runtime, self.unit)
                self.assertEqual((check.status, check.repair), (expected, None))
            for pid in (os.getpid() + 1, str(os.getpid()), None):
                path.write_text(json.dumps({"pid": pid, "state": "ready"}))
                check = doctor.daemon_check(self.runtime, self.unit)
                self.assertEqual((check.status, check.repair), ("error", None))

    def test_unavailable_alpha_is_only_a_warning_for_the_managed_opacity_watcher(self):
        for key, expected in [("opacity-watcher", "warning"), ("sfwbar", "error")]:
            self.unit["Id"] = f"kanso-{key}.service"
            path = self.runtime / f"kanso-{key}-wayfire.json"
            path.write_text(json.dumps({"pid": os.getpid(), "state": "alpha-unavailable"}))
            check = doctor.daemon_check(self.runtime, self.unit)
            self.assertEqual((check.status, check.repair), (expected, None))
            if expected == "warning":
                self.assertIn("alpha plugin", check.detail)

    def test_wayfire_probe_rejects_bad_files_without_repair(self):
        self.unit["Id"] = "kanso-sfwbar.service"
        path = self.runtime / "kanso-sfwbar-wayfire.json"
        for data in ["{", "[]", " " * 4097, "[" * 1024 + "]" * 1024]:
            path.write_text(data)
            self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "error")
        path.write_text(json.dumps({"pid": os.getpid(), "state": "ready"}))
        other = path.rename(self.runtime / "other.json")
        path.symlink_to(other)
        check = doctor.daemon_check(self.runtime, self.unit)
        self.assertEqual((check.status, check.repair), ("error", None))
        path.unlink()
        os.mkfifo(path)
        self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "error")
        self.unit.update(ActiveState="inactive", ConditionResult="no")
        self.assertEqual(doctor.daemon_check(self.runtime, self.unit).status, "skip")

    def test_no_repair_in_private_session(self):
        with patch.object(doctor, "command") as call, self.assertRaises(ValueError):
            doctor.repair(self.runtime, [doctor.daemon_check(self.runtime, self.unit)])
        call.assert_not_called()

    def test_repair_rechecks_and_limits_to_one_restart_per_cooldown(self):
        unit = self.unit["Id"]
        bad = doctor.daemon_check(self.runtime, self.unit)
        env = doctor.Check("environment", "ok", "")
        fake = doctor.Check("wayfire", "error", "", "wayfire.service")
        with patch.object(doctor, "live_session", return_value=True), \
             patch.object(doctor, "inspect", side_effect=[[env], [env, bad, fake]]), \
             patch.object(doctor, "command") as call, patch.object(doctor.time, "sleep"), \
             patch.object(doctor, "units", return_value={unit: self.unit}), \
             patch.object(doctor, "daemon_check", return_value=doctor.Check(unit, "ok", "")):
            self.assertEqual(doctor.repair(self.runtime, [bad]), [])
            self.assertEqual(doctor.repair(self.runtime, [bad, fake]), [unit])
            with self.assertRaisesRegex(ValueError, "cooldown"):
                doctor.repair(self.runtime, [bad])
            call.assert_called_once_with("systemctl", "--user", "restart", "--no-block", unit)

    def test_running_sandboxes_block_portal_restart(self):
        checks = [doctor.Check("environment", "ok", ""),
                  doctor.Check(doctor.PORTAL, "error", "", doctor.PORTAL)]
        with patch.object(doctor, "live_session", return_value=True), \
             patch.object(doctor, "inspect", return_value=checks.copy()), \
             patch.object(doctor, "flatpak_instances", return_value=[("test.App", "123")]), \
             patch.object(doctor, "command") as call, patch.object(doctor.time, "sleep"):
            self.assertEqual(doctor.repair(self.runtime, checks), [])
            call.assert_not_called()

    def test_old_sandbox_mount_reported_once_and_never_automatically_restarted(self):
        with patch.object(doctor, "flatpak_instances", return_value=[("test.App", "12"), ("test.App", "13")]), \
             patch.object(doctor, "mount_table", return_value={"/run/flatpak/doc": ("fuse.portal", "0:96")}):
            checks = doctor.other_mounts(self.runtime, {str(self.doc): ("fuse.portal", "0:67")})
            self.assertEqual(len(checks), 1)
            self.assertEqual((checks[0].name, checks[0].status, checks[0].repair), ("test.App", "warning", None))

    def test_mountinfo_decodes_escaped_paths(self):
        fixture = self.runtime / "mountinfo"
        fixture.write_text("32 1 0:96 / /tmp/a\\040b rw - fuse.portal portal rw\n")
        self.assertEqual(doctor.mount_table(fixture), {"/tmp/a b": ("fuse.portal", "0:96")})

    def test_desktop_entry_name_and_stale_notification_formatting(self):
        apps_dir = self.runtime / "apps"
        apps_dir.mkdir()
        (apps_dir / "org.telegram.desktop.desktop").write_text(
            "[Desktop Entry]\nName[ru]=Телеграм\nName=Telegram\n\n"
            "[Desktop Action quit]\nName=Quit Telegram\n",
            encoding="utf-8",
        )
        (apps_dir / "com.google.Chrome.desktop").write_text(
            "[Desktop Entry]\nName=Google Chrome\n",
            encoding="utf-8",
        )
        (apps_dir / "org.example.Control.desktop").write_text(
            "[Desktop Entry]\nName=Bad\x07Name\n",
            encoding="utf-8",
        )

        self.assertEqual(doctor.desktop_entry_name("org.telegram.desktop", [apps_dir]), "Telegram")
        self.assertEqual(doctor.desktop_entry_name("com.google.Chrome", [apps_dir]), "Google Chrome")
        self.assertEqual(doctor.desktop_entry_name("org.example.Control", [apps_dir]), "org.example.Control")
        self.assertEqual(doctor.desktop_entry_name("org.missing.App", [apps_dir]), "org.missing.App")
        self.assertEqual(doctor.desktop_entry_name("../etc/passwd", [apps_dir]), "../etc/passwd")

        summary_one, body_one = doctor.format_stale_flatpak_notification(["org.telegram.desktop"], [apps_dir])
        self.assertEqual(summary_one, "Reopen Telegram for file access")
        self.assertEqual(
            body_one,
            "File access was interrupted while Telegram was running. "
            "Fully quit Telegram and reopen it so file dialogs and drag-and-drop work.",
        )

        summary_two, body_two = doctor.format_stale_flatpak_notification(
            ["com.google.Chrome", "org.telegram.desktop"], [apps_dir]
        )
        self.assertEqual(summary_two, "Reopen apps for file access")
        self.assertIn("Google Chrome, Telegram", body_two)
        self.assertIn("Fully quit and reopen", body_two)

        _, body_many = doctor.format_stale_flatpak_notification(
            ["a.App", "b.App", "c.App", "d.App", "e.App"], [apps_dir]
        )
        self.assertIn("a.App, b.App, c.App, and 2 more", body_many)

    def test_notify_stale_flatpaks_skips_when_no_flatpaks_or_mounts_match(self):
        with patch.object(doctor, "flatpak_instances", return_value=[]), \
             patch.object(doctor, "mount_table") as mounts, \
             patch.object(doctor, "send_notification") as notify:
            self.assertEqual(doctor.notify_stale_flatpaks(self.runtime, wait_seconds=0), ([], True))
            mounts.assert_not_called()
            notify.assert_not_called()

        with patch.object(doctor, "flatpak_instances", return_value=[("org.telegram.desktop", "100")]), \
             patch.object(doctor, "mount_table", side_effect=[
                 {str(self.doc): ("fuse.portal", "0:67")},
                 {"/run/flatpak/doc": ("fuse.portal", "0:67")},
             ]), \
             patch.object(doctor, "directory_device", return_value="0:67"), \
             patch.object(doctor, "send_notification") as notify:
            self.assertEqual(doctor.notify_stale_flatpaks(self.runtime, wait_seconds=0), ([], True))
            notify.assert_not_called()

    def test_notify_stale_flatpaks_waits_for_portal_mount_and_notifies_once(self):
        with patch.object(doctor, "flatpak_instances", return_value=[
                ("org.telegram.desktop", "101"),
                ("com.google.Chrome", "102"),
                ("com.discordapp.Discord", "103"),
             ]), \
             patch.object(doctor, "mount_table", side_effect=[
                 {},  # First poll before xdg-document-portal finishes mounting FUSE
                 {str(self.doc): ("fuse.portal", "0:67")},
                 {"/run/flatpak/doc": ("fuse.portal", "0:96")},
                 {"/run/flatpak/doc": ("fuse.portal", "0:96")},
                 {"/run/flatpak/doc": ("fuse.portal", "0:67")},
             ]), \
             patch.object(doctor, "directory_device", return_value="0:67"), \
             patch.object(doctor, "desktop_entry_name", side_effect=lambda app, *_: {
                 "org.telegram.desktop": "Telegram",
                 "com.google.Chrome": "Google Chrome",
             }.get(app, app)), \
             patch.object(doctor, "send_notification", return_value=True) as notify, \
             patch.object(doctor.time, "sleep"):
            stale, delivered = doctor.notify_stale_flatpaks(self.runtime, wait_seconds=1.0)
            self.assertEqual(stale, ["com.google.Chrome", "org.telegram.desktop"])
            self.assertTrue(delivered)
            notify.assert_called_once()
            summary, body = notify.call_args.args
            self.assertEqual(summary, "Reopen apps for file access")
            self.assertIn("Google Chrome, Telegram", body)

    def test_notify_stale_flatpaks_reports_failure_when_notification_daemon_unavailable(self):
        import io
        from contextlib import redirect_stdout

        with patch.object(doctor, "flatpak_instances", return_value=[("org.telegram.desktop", "101")]), \
             patch.object(doctor, "mount_table", side_effect=[
                 {str(self.doc): ("fuse.portal", "0:67")},
                 {"/run/flatpak/doc": ("fuse.portal", "0:96")},
             ]), \
             patch.object(doctor, "directory_device", return_value="0:67"), \
             patch.object(doctor, "send_notification", return_value=False):
            stale, delivered = doctor.notify_stale_flatpaks(self.runtime, wait_seconds=0)
            self.assertEqual(stale, ["org.telegram.desktop"])
            self.assertFalse(delivered)

        buf = io.StringIO()
        with patch.object(sys, "argv", ["kanso-doctor", "--notify-stale-flatpaks", "--json"]), \
             patch.object(doctor, "notify_stale_flatpaks", return_value=(["org.telegram.desktop"], False)), \
             redirect_stdout(buf):
            rc = doctor.main()
        self.assertEqual(rc, 1)
        self.assertEqual(
            json.loads(buf.getvalue()),
            {"ok": False, "stale": ["org.telegram.desktop"], "notified": []},
        )

    def test_send_notification_never_autostarts_daemon(self):
        with patch.object(doctor, "command", return_value="u 1\n") as call:
            self.assertTrue(doctor.send_notification("Title", "Body"))
            self.assertIn("--auto-start=no", call.call_args.args)
            self.assertIn("org.freedesktop.Notifications", call.call_args.args)

    def test_document_portal_dropin_wires_stale_flatpak_notification(self):
        dropin = ROOT / "configs/etc/systemd/user/xdg-document-portal.service.d/kanso-notify-stale-flatpaks.conf"
        self.assertTrue(dropin.is_file())
        text = dropin.read_text(encoding="utf-8")
        self.assertIn("ExecStartPost=-/usr/bin/kanso-doctor --notify-stale-flatpaks", text)
        pkgbuild = (ROOT / "packages/kanso-desktop-config/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn("xdg-document-portal.service.d/kanso-notify-stale-flatpaks.conf", pkgbuild)


if __name__ == "__main__":
    unittest.main()
