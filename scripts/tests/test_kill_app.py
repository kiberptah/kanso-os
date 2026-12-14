#!/usr/bin/env python3
"""Unit and headless integration tests for kanso-kill-app (Super+Shift+Q) and Alt+F4 close keybinding."""

from __future__ import annotations

import configparser
import importlib.machinery
import importlib.util
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
KILL_APP_SCRIPT = REPO_ROOT / "configs" / "bin" / "kanso-kill-app"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"


def _load_kill_app_module():
    loader = importlib.machinery.SourceFileLoader("kanso_kill_app", str(KILL_APP_SCRIPT))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[loader.name] = module
    loader.exec_module(module)
    return module


MOD = _load_kill_app_module()


class TestAltF4ConfigWiring(unittest.TestCase):
    def test_wayfire_ini_binds_super_shift_q_kill_app_and_alt_f4_close_top_view(self) -> None:
        text = WAYFIRE_INI.read_text(encoding="utf-8")
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.read_string(text)

        # Super+Q and Alt+F4 use Wayfire's normal close_top_view; Super+Shift+Q invokes kanso-kill-app
        self.assertEqual(parser["core"]["close_top_view"].strip(), "<super> KEY_Q | <alt> KEY_F4")
        self.assertEqual(parser["command"]["binding_kill_app"].strip(), "<super> <shift> KEY_Q")
        self.assertEqual(parser["command"]["command_kill_app"].strip(), "kanso-kill-app")

        # Ctrl+Q must not be hijacked by Wayfire (stays app-handled)
        self.assertNotIn("<ctrl> KEY_Q", text)

    def test_pkgbuild_installs_kanso_kill_app(self) -> None:
        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -Dm755 "${src}/bin/kanso-kill-app"', pkgbuild)
        self.assertIn('"${pkgdir}/usr/bin/kanso-kill-app"', pkgbuild)
        self.assertTrue(os.access(KILL_APP_SCRIPT, os.X_OK), "configs/bin/kanso-kill-app must be executable")


class TestKillAppLogic(unittest.TestCase):
    def test_is_killable_view_filters_desktop_shell_surfaces(self) -> None:
        self.assertTrue(
            MOD.is_killable_view(
                {"id": 22, "pid": 1234, "app-id": "firefox", "role": "toplevel", "type": "toplevel", "mapped": True}
            )
        )
        self.assertFalse(
            MOD.is_killable_view(
                {"id": 4, "pid": 100, "app-id": "sfwbar", "role": "desktop-environment", "type": "panel", "mapped": True}
            )
        )
        self.assertFalse(
            MOD.is_killable_view(
                {"id": 6, "pid": 101, "app-id": "awww-daemon", "role": "desktop-environment", "type": "background", "mapped": True}
            )
        )
        self.assertFalse(
            MOD.is_killable_view(
                {"id": 9, "pid": 102, "app-id": "kanso-launcher", "role": "desktop-environment", "type": "overlay", "mapped": True}
            )
        )
        self.assertFalse(
            MOD.is_killable_view(
                {"id": 18, "pid": 103, "app-id": "v2rayN", "role": "toplevel", "type": "toplevel", "mapped": False}
            )
        )

    def test_protected_processes_vs_regular_apps(self) -> None:
        self.assertNotIn("swaync", MOD.PROTECTED_PROCESS_NAMES)
        protected_cases = [
            MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), None),
            MOD.ProcInfo(11, 10, 10, "Xwayland", "/usr/bin/Xwayland", ("Xwayland", ":0"), None),
            MOD.ProcInfo(12, 1, 10, "sfwbar", "/usr/bin/sfwbar", ("sfwbar",), None),
            MOD.ProcInfo(13, 1, 10, "kanso-notificat", "/usr/bin/kanso-notifications-daemon", ("kanso-notifications-daemon",), None),
            MOD.ProcInfo(14, 1, 10, "kanso-launcher-", "/usr/bin/kanso-launcher-daemon", ("/usr/bin/kanso-launcher-daemon",), None),
            MOD.ProcInfo(24, 1, 10, "kanso-calendar-", "/usr/bin/kanso-calendar-daemon", ("/usr/bin/kanso-calendar-daemon",), None),
            MOD.ProcInfo(15, 1, 10, "kanso-switcher-", "/usr/bin/kanso-switcher-daemon", ("/usr/bin/kanso-switcher-daemon",), None),
            MOD.ProcInfo(16, 1, 10, "kanso-prompter", "/usr/bin/kanso-prompter", ("kanso-prompter",), None),
            MOD.ProcInfo(17, 1, 10, "xdg-desktop-por", "/usr/lib/xdg-desktop-portal-gtk", ("/usr/lib/xdg-desktop-portal-gtk",), None),
            MOD.ProcInfo(18, 1, 10, "xfce-polkit", "/usr/lib/xfce-polkit/xfce-polkit", ("/usr/lib/xfce-polkit/xfce-polkit",), None),
            MOD.ProcInfo(19, 1, 10, "kanso-settings", "/usr/bin/kanso-settings", ("kanso-settings", "watch-opacity"), None),
            MOD.ProcInfo(20, 1, 10, "kanso-settings", "/usr/bin/kanso-settings", ("kanso-settings", "bluetooth", "--applet"), None),
        ]
        for proc in protected_cases:
            self.assertTrue(MOD.is_protected_process(proc), f"Expected protected: {proc}")

        killable_cases = [
            MOD.ProcInfo(20, 1, 20, "firefox", "/usr/lib/firefox/firefox", ("/usr/lib/firefox/firefox",), None),
            MOD.ProcInfo(21, 1, 21, "foot", "/usr/bin/foot", ("foot",), None),
            MOD.ProcInfo(22, 1, 22, "Discord", "/app/discord/Discord", ("/app/discord/Discord",), None),
            MOD.ProcInfo(23, 1, 10, "kanso-settings", "/usr/bin/kanso-settings", ("kanso-settings", "daemon"), None),
        ]
        for proc in killable_cases:
            self.assertFalse(MOD.is_protected_process(proc), f"Expected killable: {proc}")

    def test_force_close_only_dismisses_the_focused_thunar_portal_dialog(self) -> None:
        exe = "/usr/bin/thunar"
        portal = MOD.ProcInfo(40, 1, 40, "thunar", exe, (exe, "--kanso-portal"), None)
        view = {"id": 42, "pid": portal.pid, "role": "toplevel", "mapped": True}
        with (
            mock.patch.object(MOD, "scan_user_processes", return_value={portal.pid: portal}),
            mock.patch.object(MOD, "collect_self_and_ancestors", return_value=set()),
            mock.patch.object(MOD, "close_wayfire_view") as close,
            mock.patch.object(MOD, "send_signal_to_pids") as signal,
        ):
            self.assertEqual(MOD.stop_focused_app(view_override=view, sock_path="test"), 0)
            close.assert_called_once_with("test", 42)
            signal.assert_not_called()
        for args in ((), ("--daemon",), ("--kanso-chooser",), ("--", "--kanso-portal")):
            normal = MOD.ProcInfo(41, 1, 41, "Thunar", exe, (exe, *args), None)
            self.assertFalse(MOD.is_protected_process(normal), args)

    def test_collect_target_pids_descendants_and_dedicated_app_scope(self) -> None:
        ff_scope = "/user.slice/user-1001.slice/user@1001.service/app.slice/run-p200-i999.scope"
        sess_scope = "/user.slice/user-1001.slice/session-7.scope"
        procs = {
            10: MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), sess_scope),
            50: MOD.ProcInfo(50, 10, 10, "kanso-kill-app", "/usr/bin/python3", ("python3", "kanso-kill-app"), sess_scope),
            100: MOD.ProcInfo(100, 1, 10, "kanso-launcher-", "/usr/bin/kanso-launcher-daemon", ("kanso-launcher-daemon",), sess_scope),
            200: MOD.ProcInfo(200, 100, 200, "firefox", "/usr/lib/firefox/firefox", ("firefox",), ff_scope),
            201: MOD.ProcInfo(201, 200, 200, "forkserver", "/usr/lib/firefox/firefox", ("firefox", "-contentproc"), ff_scope),
            202: MOD.ProcInfo(202, 201, 200, "Web Content", "/usr/lib/firefox/firefox", ("firefox", "-contentproc"), ff_scope),
            # Detached helper reparented to PID 1 inside Firefox's dedicated app.slice scope:
            203: MOD.ProcInfo(203, 1, 203, "crashhelper", "/usr/lib/firefox/crashhelper", ("crashhelper",), ff_scope),
            # Unrelated app in session scope:
            300: MOD.ProcInfo(300, 1, 10, "v2rayN", "/home/test/v2rayN", ("v2rayN",), sess_scope),
        }
        targets = MOD.collect_target_pids(200, procs, self_pid=50, ancestors={50, 10})
        self.assertEqual(targets, [200, 201, 202, 203])

    def test_collect_target_pids_does_not_kill_parent_terminal_in_shared_scope(self) -> None:
        term_scope = "/user.slice/user-1001.slice/user@1001.service/app.slice/run-p400-i1.scope"
        sess_scope = "/user.slice/user-1001.slice/session-7.scope"
        procs = {
            10: MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), sess_scope),
            50: MOD.ProcInfo(50, 10, 10, "kanso-kill-app", "/usr/bin/python3", ("python3", "kanso-kill-app"), sess_scope),
            400: MOD.ProcInfo(400, 1, 400, "foot", "/usr/bin/foot", ("foot",), term_scope),
            401: MOD.ProcInfo(401, 400, 401, "bash", "/usr/bin/bash", ("bash",), term_scope),
            402: MOD.ProcInfo(402, 401, 402, "mpv", "/usr/bin/mpv", ("mpv", "clip.mp4"), term_scope),
            403: MOD.ProcInfo(403, 402, 402, "yt-dlp", "/usr/bin/yt-dlp", ("yt-dlp",), term_scope),
        }
        # Focused view is mpv (402), whose parent bash (401) is in the SAME scope:
        # must kill ONLY mpv + its child yt-dlp, leaving foot + bash alive.
        targets = MOD.collect_target_pids(402, procs, self_pid=50, ancestors={50, 10})
        self.assertEqual(targets, [402, 403])

    def test_collect_target_pids_never_sweeps_session_scope_or_shared_pgid(self) -> None:
        sess_scope = "/user.slice/user-1001.slice/session-7.scope"
        procs = {
            10: MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), sess_scope),
            50: MOD.ProcInfo(50, 10, 10, "kanso-kill-app", "/usr/bin/python3", ("python3", "kanso-kill-app"), sess_scope),
            300: MOD.ProcInfo(300, 1, 10, "v2rayN", "/home/test/v2rayN", ("v2rayN",), sess_scope),
            301: MOD.ProcInfo(301, 300, 10, "xray", "/home/test/xray", ("xray",), sess_scope),
            302: MOD.ProcInfo(302, 1, 10, "antigravity", "/home/test/antigravity", ("antigravity",), sess_scope),
        }
        # v2rayN and antigravity share session-7.scope and PGID 10 with wayfire.
        # Killing v2rayN must ONLY target v2rayN (300) and its child xray (301).
        targets = MOD.collect_target_pids(300, procs, self_pid=50, ancestors={50, 10})
        self.assertEqual(targets, [300, 301])

    def test_collect_target_pids_refuses_protected_or_ancestor(self) -> None:
        sess_scope = "/user.slice/user-1001.slice/session-7.scope"
        procs = {
            10: MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), sess_scope),
            50: MOD.ProcInfo(50, 10, 10, "kanso-kill-app", "/usr/bin/python3", ("python3", "kanso-kill-app"), sess_scope),
            60: MOD.ProcInfo(60, 1, 60, "xdg-desktop-por", "/usr/lib/xdg-desktop-portal-gtk", ("xdg-desktop-portal-gtk",), sess_scope),
        }
        self.assertEqual(MOD.collect_target_pids(10, procs, self_pid=50, ancestors={50, 10}), [])
        self.assertEqual(MOD.collect_target_pids(50, procs, self_pid=50, ancestors={50, 10}), [])
        self.assertEqual(MOD.collect_target_pids(60, procs, self_pid=50, ancestors={50, 10}), [])

    def test_flatpak_detection_from_info_and_cgroup(self) -> None:
        info = "[Application]\nname=com.discordapp.Discord\nruntime=org.freedesktop.Platform\n"
        self.assertEqual(MOD.parse_flatpak_info(info), "com.discordapp.Discord")
        self.assertEqual(
            MOD.extract_flatpak_id_from_cgroup(
                "/user.slice/user-1001.slice/user@1001.service/app.slice/app-flatpak-com.discordapp.Discord-3952611813.scope"
            ),
            "com.discordapp.Discord",
        )
        self.assertEqual(
            MOD.extract_flatpak_id_from_cgroup(
                r"/user.slice/user-1001.slice/user@1001.service/app.slice/app-flatpak-org.gnome.foo\x2dbar-12345.scope"
            ),
            "org.gnome.foo-bar",
        )
        self.assertIsNone(
            MOD.extract_flatpak_id_from_cgroup("/user.slice/user-1001.slice/session-7.scope")
        )

    def test_pid_reuse_protection_skips_mismatched_starttime_before_sigkill(self) -> None:
        sess_scope = "/user.slice/user-1001.slice/session-7.scope"
        # Simulate PID 300 exiting during grace period and being reused (new starttime=9999 vs 1111),
        # while PID 301 is still the original hung child (starttime=2222).
        fresh_procs = {
            10: MOD.ProcInfo(10, 1, 10, "wayfire", "/usr/bin/wayfire", ("wayfire",), sess_scope, starttime=100),
            50: MOD.ProcInfo(50, 10, 10, "kanso-kill-app", "/usr/bin/python3", ("python3", "kanso-kill-app"), sess_scope, starttime=200),
            300: MOD.ProcInfo(300, 1, 300, "unrelated-new", "/usr/bin/foot", ("foot",), sess_scope, starttime=9999),
            301: MOD.ProcInfo(301, 1, 301, "hung-child", "/usr/bin/hung", ("hung",), sess_scope, starttime=2222),
        }
        expected_starttimes = {300: 1111, 301: 2222, 302: 3333}
        kill_list = MOD.resolve_sigkill_targets(
            [300, 301, 302],
            expected_starttimes,
            fresh_procs,
            self_pid=50,
            fresh_ancestors={50, 10},
        )
        self.assertEqual(kill_list, [301])

        # Verify is_pid_alive / wait_for_pids_exit treat mismatched starttime as exited
        with tempfile.TemporaryDirectory() as tmp:
            proc_root = Path(tmp)
            pdir = proc_root / "300"
            pdir.mkdir()
            stat_fields = ["S", "1", "300"] + ["0"] * 16 + ["9999"] + ["0"] * 10
            (pdir / "stat").write_text(f"300 (unrelated-new) {' '.join(stat_fields)}\n", encoding="utf-8")
            self.assertTrue(MOD.is_pid_alive(300, proc_root=proc_root, expected_starttime=9999))
            self.assertFalse(MOD.is_pid_alive(300, proc_root=proc_root, expected_starttime=1111))
            self.assertEqual(
                MOD.wait_for_pids_exit([300], 0.05, proc_root=proc_root, expected_starttimes={300: 1111}),
                [],
            )


class TestKillAppSubprocessIntegration(unittest.TestCase):
    def test_dry_run_does_not_kill_target_process(self) -> None:
        child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
        try:
            proc = subprocess.run(
                [str(KILL_APP_SCRIPT), "--dry-run", "--pid", str(child.pid)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("[DRY-RUN]", proc.stdout)
            self.assertIn(str(child.pid), proc.stdout)
            self.assertIsNone(child.poll(), "--dry-run must not terminate the target process")
        finally:
            child.kill()
            child.wait(timeout=5)

    def test_kills_stubborn_process_and_child_with_sigkill_escalation(self) -> None:
        # Spawn a parent that ignores SIGTERM and spawns a grandchild that also ignores SIGTERM.
        with tempfile.TemporaryDirectory() as tmpdir:
            grandchild_pid_file = Path(tmpdir) / "gc.pid"
            script = (
                "import signal, subprocess, sys, time; "
                "signal.signal(signal.SIGTERM, signal.SIG_IGN); "
                "gc = subprocess.Popen([sys.executable, '-c', "
                "'import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(60)']); "
                f"open({str(grandchild_pid_file)!r}, 'w').write(str(gc.pid)); "
                "time.sleep(60)"
            )
            parent = subprocess.Popen([sys.executable, "-c", script])
            gc_pid: int | None = None
            try:
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline:
                    if grandchild_pid_file.is_file() and grandchild_pid_file.read_text().strip().isdigit():
                        gc_pid = int(grandchild_pid_file.read_text().strip())
                        break
                    time.sleep(0.02)
                self.assertIsNotNone(gc_pid, "grandchild did not start in time")
                assert gc_pid is not None

                proc = subprocess.run(
                    [str(KILL_APP_SCRIPT), "--grace-ms", "100", "--pid", str(parent.pid)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(proc.returncode, 0, proc.stderr)

                parent.wait(timeout=3)
                self.assertIsNotNone(parent.returncode)
                # Verify grandchild was also terminated completely.
                self.assertFalse(MOD.is_pid_alive(gc_pid), f"grandchild pid {gc_pid} survived kill")
            finally:
                if parent.poll() is None:
                    parent.kill()
                    parent.wait(timeout=3)
                if gc_pid is not None and MOD.is_pid_alive(gc_pid):
                    try:
                        os.kill(gc_pid, 9)
                    except OSError:
                        pass

    def test_mock_wayfire_ipc_kills_focused_app_and_falls_back_for_missing_pid(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            sock_path = os.path.join(tmpdir, "wayfire-test.socket")
            calls: list[dict] = []
            dummy = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
            focused_reply: dict = {
                "result": "ok",
                "info": {
                    "id": 42,
                    "pid": dummy.pid,
                    "app-id": "dummy-app",
                    "role": "toplevel",
                    "type": "toplevel",
                    "mapped": True,
                    "parent": -1,
                },
            }

            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            server.bind(sock_path)
            server.listen(5)
            server.settimeout(5.0)
            stop_event = threading.Event()

            def serve() -> None:
                while not stop_event.is_set():
                    try:
                        conn, _ = server.accept()
                    except socket.timeout:
                        continue
                    except OSError:
                        break
                    with conn:
                        hdr = conn.recv(4)
                        if len(hdr) < 4:
                            continue
                        length = struct.unpack("<I", hdr)[0]
                        body = conn.recv(length)
                        req = json.loads(body.decode("utf-8"))
                        calls.append(req)
                        method = req.get("method")
                        if method == "window-rules/get-focused-view":
                            resp = focused_reply
                        elif method == "window-rules/close-view":
                            resp = {"result": "ok"}
                        else:
                            resp = {"error": "unknown"}
                        out = json.dumps(resp).encode("utf-8")
                        conn.sendall(struct.pack("<I", len(out)) + out)

            thread = threading.Thread(target=serve, daemon=True)
            thread.start()
            try:
                # 1. Focused regular app -> kills dummy process via IPC PID
                rc = MOD.stop_focused_app(sock_path=sock_path, grace_ms=100)
                self.assertEqual(rc, 0)
                dummy.wait(timeout=3)
                self.assertIsNotNone(dummy.returncode)

                # 2. Focused view without PID -> falls back to window-rules/close-view
                calls.clear()
                focused_reply = {
                    "result": "ok",
                    "info": {
                        "id": 99,
                        "pid": -1,
                        "app-id": "xwayland-no-pid",
                        "role": "toplevel",
                        "type": "toplevel",
                        "mapped": True,
                        "parent": -1,
                    },
                }
                rc = MOD.stop_focused_app(sock_path=sock_path, grace_ms=100)
                self.assertEqual(rc, 0)
                methods = [c["method"] for c in calls]
                self.assertEqual(methods, ["window-rules/get-focused-view", "window-rules/close-view"])
                self.assertEqual(calls[1]["data"], {"id": 99})
            finally:
                stop_event.set()
                server.close()
                thread.join(timeout=2)
                if dummy.poll() is None:
                    dummy.kill()
                    dummy.wait(timeout=3)


if __name__ == "__main__":
    unittest.main()
