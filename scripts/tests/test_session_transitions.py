#!/usr/bin/env python3
"""Unit and config integration tests for Kanso OS silent tty1 handoff and login/logout fade transitions."""

from __future__ import annotations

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
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
FADE_CLI = REPO_ROOT / "configs" / "bin" / "kanso-session-fade"
SESSION_CLI = REPO_ROOT / "configs" / "bin" / "kanso-session"
THEME_CLI = REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle"
GREETD_DROPIN = REPO_ROOT / "configs" / "etc" / "systemd" / "system" / "greetd.service.d" / "kanso.conf"
GREETER_INI = REPO_ROOT / "configs" / "etc" / "greetd" / "kanso-wayfire-greeter.ini"
REGREET_TOML = REPO_ROOT / "configs" / "etc" / "greetd" / "kanso-regreet.toml"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
BOOTLOADER_CONF = REPO_ROOT / "calamares" / "modules" / "bootloader.conf"
BOOT_ENTRIES_SH = REPO_ROOT / "calamares" / "jobs" / "boot-entries.sh"
ARCHISO_ENTRY = REPO_ROOT / "archiso" / "efiboot" / "loader" / "entries" / "01-kanso-default.conf"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
WAYFIRE_PKGBUILD = REPO_ROOT / "packages" / "wayfire" / "PKGBUILD"
WAYFIRE_FADE_PATCH = REPO_ROOT / "packages" / "wayfire" / "system-fade-cursor.patch"


def load_fade_module():
    loader = importlib.machinery.SourceFileLoader("kanso_session_fade", str(FADE_CLI))
    spec = importlib.util.spec_from_loader("kanso_session_fade", loader)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class TestSessionFadeCli(unittest.TestCase):
    def test_easing_and_alpha_curves(self) -> None:
        mod = load_fade_module()
        self.assertAlmostEqual(mod.compute_alpha(0.0, 240, "out"), 0.0)
        self.assertAlmostEqual(mod.compute_alpha(120.0, 240, "out"), 0.5)
        self.assertAlmostEqual(mod.compute_alpha(240.0, 240, "out"), 1.0)
        self.assertAlmostEqual(mod.compute_alpha(400.0, 240, "out"), 1.0)

        self.assertAlmostEqual(mod.compute_alpha(0.0, 240, "in"), 1.0)
        self.assertAlmostEqual(mod.compute_alpha(120.0, 240, "in"), 0.5)
        self.assertAlmostEqual(mod.compute_alpha(240.0, 240, "in"), 0.0)
        self.assertAlmostEqual(mod.compute_alpha(0.0, 0, "out"), 1.0)
        self.assertAlmostEqual(mod.compute_alpha(0.0, 0, "in"), 0.0)

    def test_parse_args_and_clamping(self) -> None:
        mod = load_fade_module()
        args = mod.parse_args(["--duration-ms", "99999", "--hold-ms", "-5", "--", "pkill", "-TERM", "-x", "wayfire"])
        self.assertEqual(args.direction, "out")
        self.assertEqual(args.duration_ms, mod.MAX_DURATION_MS)
        self.assertEqual(args.hold_ms, mod.MIN_HOLD_MS)
        self.assertEqual(args.command, ["pkill", "-TERM", "-x", "wayfire"])

    def test_check_and_dry_run_headless(self) -> None:
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
        res_check = subprocess.run(
            [sys.executable, str(FADE_CLI), "--check"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res_check.returncode, 0, res_check.stderr)
        self.assertIn("[OK] kanso-session-fade", res_check.stdout)

        res_dry = subprocess.run(
            [sys.executable, str(FADE_CLI), "--dry-run", "--duration-ms", "200", "--", "pkill", "-TERM", "-x", "wayfire"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res_dry.returncode, 0, res_dry.stderr)
        self.assertIn("duration_ms=200", res_dry.stdout)
        self.assertIn("pkill -TERM -x wayfire", res_dry.stdout)

    def test_headless_fallback_executes_command_immediately(self) -> None:
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
        res = subprocess.run(
            [sys.executable, str(FADE_CLI), "--", sys.executable, "-c", "print('fade-fallback-ok')"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(res.stdout.strip(), "fade-fallback-ok")

    def test_wayfire_ipc_fade_out_roundtrip(self) -> None:
        mod = load_fade_module()
        received: list[dict[str, object]] = []
        with tempfile.TemporaryDirectory() as tmp:
            sock_path = Path(tmp) / "wayfire-test.socket"
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv.bind(str(sock_path))
            srv.listen(1)

            def serve_once() -> None:
                conn, _ = srv.accept()
                with conn:
                    hdr = conn.recv(4)
                    (n,) = struct.unpack("<I", hdr)
                    req = json.loads(conn.recv(n).decode("utf-8"))
                    received.append(req)
                    reply = json.dumps({"result": "ok", "duration_ms": 220}).encode("utf-8")
                    conn.sendall(struct.pack("<I", len(reply)) + reply)

            t = threading.Thread(target=serve_once, daemon=True)
            t.start()
            try:
                actual = mod.trigger_wayfire_ipc_fade_out(240, sock_path=sock_path)
            finally:
                t.join(timeout=2.0)
                srv.close()

            self.assertEqual(actual, 220)
            self.assertEqual(
                received,
                [{"method": "animate/fade-out", "data": {"duration_ms": 240}}],
            )

    def test_wayfire_ipc_fade_cancel_on_nonzero_command_exit(self) -> None:
        mod = load_fade_module()
        for cmd_rc, expected_methods in (
            (1, ["animate/fade-out", "animate/fade-cancel"]),
            (0, ["animate/fade-out"]),
        ):
            received: list[dict[str, object]] = []
            with tempfile.TemporaryDirectory() as tmp:
                sock_path = Path(tmp) / "wayfire-test.socket"
                srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                srv.bind(str(sock_path))
                srv.listen(4)
                stop_evt = threading.Event()
                srv.settimeout(0.1)

                def serve_loop() -> None:
                    while not stop_evt.is_set():
                        try:
                            conn, _ = srv.accept()
                        except socket.timeout:
                            continue
                        except OSError:
                            break
                        with conn:
                            hdr = conn.recv(4)
                            if len(hdr) < 4:
                                continue
                            (n,) = struct.unpack("<I", hdr)
                            req = json.loads(conn.recv(n).decode("utf-8"))
                            received.append(req)
                            reply = json.dumps({"result": "ok", "duration_ms": 10}).encode("utf-8")
                            conn.sendall(struct.pack("<I", len(reply)) + reply)

                t = threading.Thread(target=serve_loop, daemon=True)
                t.start()
                try:
                    with mock.patch.dict(
                        os.environ,
                        {"WAYLAND_DISPLAY": "wayland-test", "WAYFIRE_SOCKET": str(sock_path)},
                        clear=False,
                    ):
                        rc = mod.run_wayland_fade(
                            direction="out",
                            duration_ms=10,
                            hold_ms=0,
                            command=[sys.executable, "-c", f"raise SystemExit({cmd_rc})"],
                        )
                finally:
                    stop_evt.set()
                    t.join(timeout=2.0)
                    srv.close()

                self.assertEqual(rc, cmd_rc)
                self.assertEqual([r["method"] for r in received], expected_methods)
                if cmd_rc != 0:
                    self.assertEqual(received[1]["data"], {"duration_ms": 180})

    def test_single_instance_lock_unwritable_and_unset_runtime_dir_proceeds(self) -> None:
        mod = load_fade_module()
        with tempfile.TemporaryDirectory() as tmp:
            # 1. Unwritable XDG_RUNTIME_DIR -> proceeds without lock instead of dropping transition
            blocked_path = Path(tmp) / "not-a-dir"
            blocked_path.write_text("file", encoding="utf-8")
            env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
            env["XDG_RUNTIME_DIR"] = str(blocked_path)
            res = subprocess.run(
                [sys.executable, str(FADE_CLI), "--", sys.executable, "-c", "print('unwritable-ok')"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(res.stdout.strip(), "unwritable-ok")
            self.assertIn("warning:", res.stderr)

            # 2. Unset XDG_RUNTIME_DIR -> proceeds without /tmp fallback
            env_unset = {k: v for k, v in env.items() if k != "XDG_RUNTIME_DIR"}
            with mock.patch.dict(os.environ, env_unset, clear=True):
                proceed, fh = mod.acquire_single_instance_lock()
                self.assertTrue(proceed)
                self.assertIsNone(fh)

            # 3. Held lock returns (False, None) without truncating existing lock content
            rt_dir = Path(tmp) / "runtime"
            rt_dir.mkdir()
            with mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": str(rt_dir)}, clear=False):
                proceed1, fh1 = mod.acquire_single_instance_lock()
                self.assertTrue(proceed1)
                self.assertIsNotNone(fh1)
                assert fh1 is not None
                try:
                    proceed2, fh2 = mod.acquire_single_instance_lock()
                    self.assertFalse(proceed2)
                    self.assertIsNone(fh2)
                    lock_contents = (rt_dir / "kanso-session-fade.lock").read_text(encoding="utf-8").strip()
                    self.assertTrue(lock_contents.isdigit())
                finally:
                    fh1.close()


class TestSilentTtyAndTransitionConfigs(unittest.TestCase):
    def test_kanso_session_wipes_tty_and_routes_logs_to_journald(self) -> None:
        text = SESSION_CLI.read_text(encoding="utf-8")
        self.assertIn(r"\033[?25l\033[2J\033[H", text)
        self.assertIn("systemd-cat -t kanso-session -- /usr/bin/wayfire", text)
        self.assertIn("kanso.software_render=1", text)
        self.assertIn("compgen -G '/dev/dri/card*'", text)
        self.assertLess(
            text.index("_is_greeter=0"),
            text.index("kanso-sync-desktop-activation.py"),
        )
        self.assertIn("^[A-Za-z_][A-Za-z0-9_]*$", text)

    def test_greetd_dropin_silences_and_clears_tty1(self) -> None:
        text = GREETD_DROPIN.read_text(encoding="utf-8")
        self.assertIn("StandardOutput=null", text)
        self.assertIn("StandardError=journal", text)
        self.assertIn(r"\033[?25l\033[2J\033[H", text)
        self.assertIn("/dev/tty1", text)

    def test_greeter_wayfire_enables_fade_in_and_fade_out(self) -> None:
        text = GREETER_INI.read_text(encoding="utf-8")
        self.assertIn("plugins = animate autostart blur ipc", text)
        self.assertIn("background_color = 0.0 0.0 0.0 1.0", text)
        self.assertIn("open_animation = none", text)
        self.assertIn("close_animation = none", text)
        self.assertIn('system_fade_out_for = app_id is "apps.regreet"', text)
        self.assertIn("fade_out_duration = 250ms circle", text)
        self.assertIn("startup_duration =", text)
        self.assertIn("sleep 0.32; pkill -TERM -x wayfire", text)

    def test_regreet_power_commands_use_session_fade(self) -> None:
        text = REGREET_TOML.read_text(encoding="utf-8")
        self.assertIn('reboot = ["kanso-session-fade"', text)
        self.assertIn('poweroff = ["kanso-session-fade"', text)

    def test_wayfire_ini_uses_black_base_and_curtain_exclusions(self) -> None:
        text = WAYFIRE_INI.read_text(encoding="utf-8")
        self.assertIn("background_color = 0.0 0.0 0.0 1.0", text)
        self.assertIn("kanso-session.target", text)
        self.assertNotIn("sleep 0.4", text)
        self.assertIn('!(app_id is "kanso-session-fade")', text)
        self.assertIn('app_id is "kanso-session-fade"', text)
        self.assertIn("startup_duration = 450ms circle", text)
        self.assertIn("fade_out_duration = 240ms circle", text)

        wallpaper_helper = (
            REPO_ROOT / "configs" / "lib" / "kanso-apply-wallpaper"
        ).read_text(encoding="utf-8")
        self.assertIn("awww query", wallpaper_helper)
        self.assertNotIn("sleep 0.4", wallpaper_helper)

    def test_theme_toggle_keeps_core_background_pure_black(self) -> None:
        text = THEME_CLI.read_text(encoding="utf-8")
        self.assertIn('"core": {"background_color": "0.0 0.0 0.0 1.0"}', text)
        self.assertIn('"expo": {"background": m["wf_bg"]}', text)

    def test_kernel_cmdline_suppresses_boot_text_and_vt_cursor(self) -> None:
        for path in (BOOTLOADER_CONF, BOOT_ENTRIES_SH, ARCHISO_ENTRY):
            text = path.read_text(encoding="utf-8")
            for param in ("loglevel=3", "rd.udev.log_level=3", "vt.global_cursor_default=0"):
                self.assertIn(param, text, f"missing {param} in {path.name}")

    def test_pkgbuilds_wire_session_fade_greetd_dropin_and_wayfire_desktop(self) -> None:
        desktop_pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("bin/kanso-session-fade", desktop_pkg)
        self.assertIn("greetd.service.d/kanso.conf", desktop_pkg)
        self.assertIn("'gtk-layer-shell'", desktop_pkg)
        self.assertIn("'python-gobject'", desktop_pkg)
        self.assertIn("'python-cairo'", desktop_pkg)

        wf_pkg = WAYFIRE_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("Exec=/usr/bin/kanso-session", wf_pkg)
        self.assertIn("system-fade-cursor.patch", wf_pkg)

        fade_patch = WAYFIRE_FADE_PATCH.read_text(encoding="utf-8")
        self.assertIn("set_system_fade_alpha", fade_patch)
        self.assertIn("wlr_output_lock_software_cursors", fade_patch)
        self.assertIn("animate/fade-out", fade_patch)
        self.assertIn("system_fade_out_for", fade_patch)


if __name__ == "__main__":
    unittest.main()
