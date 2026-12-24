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
        wrapper = THEME_CLI.read_text(encoding="utf-8")
        self.assertIn("kanso-settings", wrapper)
        acrylic_rs = (
            REPO_ROOT / "apps" / "kanso-settings" / "crates" / "kanso-settings-core" / "src" / "acrylic.rs"
        ).read_text(encoding="utf-8")
        self.assertIn('"background_color".to_string(),', acrylic_rs)
        self.assertIn('"0.0 0.0 0.0 1.0".to_string()', acrylic_rs)
        self.assertIn('"expo".to_string(),', acrylic_rs)

    def test_kernel_cmdline_suppresses_boot_text_and_vt_cursor(self) -> None:
        for path in (BOOTLOADER_CONF, BOOT_ENTRIES_SH, ARCHISO_ENTRY):
            text = path.read_text(encoding="utf-8")
            for param in ("loglevel=3", "rd.udev.log_level=3", "vt.global_cursor_default=0"):
                self.assertIn(param, text, f"missing {param} in {path.name}")

    def test_pkgbuilds_wire_session_fade_greetd_dropin_and_wayfire_desktop(self) -> None:
        desktop_pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("bin/kanso-session-fade", desktop_pkg)
        self.assertIn("greetd.service.d/kanso.conf", desktop_pkg)
        self.assertIn("session-.scope.d/50-kanso-compositor.conf", desktop_pkg)
        self.assertIn("'gtk-layer-shell'", desktop_pkg)
        self.assertIn("'python-gobject'", desktop_pkg)
        self.assertIn("'python-cairo'", desktop_pkg)

        scope_dropin = (
            REPO_ROOT / "configs" / "etc" / "systemd" / "system" / "session-.scope.d" / "50-kanso-compositor.conf"
        ).read_text(encoding="utf-8")
        self.assertIn("CPUWeight=500", scope_dropin)
        self.assertIn("IOWeight=500", scope_dropin)
        self.assertIn("MemoryLow=256M", scope_dropin)
        for unit in ("user.slice", "user-.slice"):
            path = f"systemd/system/{unit}.d/50-kanso-compositor.conf"
            self.assertIn(f"usr/lib/{path}", desktop_pkg)
            dropin = (REPO_ROOT / "configs/etc" / path).read_text(encoding="utf-8")
            self.assertIn("[Slice]\nMemoryLow=256M", dropin)

        wf_pkg = WAYFIRE_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("Exec=/usr/bin/kanso-session", wf_pkg)
        self.assertIn("system-fade-cursor.patch", wf_pkg)

        fade_patch = WAYFIRE_FADE_PATCH.read_text(encoding="utf-8")
        self.assertIn("set_system_fade_alpha", fade_patch)
        self.assertIn("wlr_output_lock_software_cursors", fade_patch)
        self.assertIn("animate/fade-out", fade_patch)
        self.assertIn("system_fade_out_for", fade_patch)


_SESSION_STUB_WAYFIRE = """#!/usr/bin/env bash
printf '%s\\n' "$*" > "${STUB_DIR}/wayfire.args"
trap 'echo TERM >> "${STUB_DIR}/wayfire.signals"; exit 143' TERM
trap 'echo HUP >> "${STUB_DIR}/wayfire.signals"; exit 129' HUP
if [[ -n "${STUB_WAYFIRE_EXIT:-}" ]]; then
    exit "${STUB_WAYFIRE_EXIT}"
fi
echo "$$" > "${STUB_DIR}/wayfire.pid.tmp"
mv "${STUB_DIR}/wayfire.pid.tmp" "${STUB_DIR}/wayfire.pid"
while :; do sleep 0.05; done
"""

_SESSION_STUB_SYSTEMD_CAT = """#!/usr/bin/env bash
printf 'systemd-cat %s\\n' "$*" >> "${STUB_DIR}/calls.log"
while (($# > 0)) && [[ "$1" != "--" ]]; do shift; done
shift
exec "$@"
"""

_SESSION_STUB_LOGGER = """#!/usr/bin/env bash
printf '%s %s\\n' "$(basename "$0")" "$*" >> "${STUB_DIR}/calls.log"
exit 0
"""


def _reset_session_signals() -> None:
    # Test runners/agents may start us with SIGHUP ignored (nohup-like); bash cannot trap
    # signals that were ignored on entry, so restore the defaults a real login has.
    import signal

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, signal.SIG_DFL)


class TestKansoSessionSupervisorBehavior(unittest.TestCase):
    """Runs a temp copy of kanso-session with stubbed wayfire/systemctl/systemd-cat."""

    def setUp(self) -> None:
        import shutil

        if shutil.which("bash") is None:
            self.skipTest("bash required")
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)
        self.stub_dir = self.tmp / "stub"
        self.stub_bin = self.tmp / "bin"
        self.lib_dir = self.tmp / "lib"
        for d in (self.stub_dir, self.stub_bin, self.lib_dir, self.tmp / "home", self.tmp / "run"):
            d.mkdir(mode=0o700)
        (self.stub_dir / "calls.log").write_text("", encoding="utf-8")

        def write_exec(path: Path, content: str) -> None:
            path.write_text(content, encoding="utf-8")
            path.chmod(0o755)

        write_exec(self.stub_bin / "wayfire", _SESSION_STUB_WAYFIRE)
        write_exec(self.stub_bin / "systemd-cat", _SESSION_STUB_SYSTEMD_CAT)
        write_exec(self.stub_bin / "systemctl", _SESSION_STUB_LOGGER)
        write_exec(self.stub_bin / "id", '#!/usr/bin/env bash\necho "${STUB_UID:-1000}"\n')
        write_exec(self.stub_bin / "systemd-detect-virt", "#!/usr/bin/env bash\necho none\nexit 1\n")
        write_exec(self.lib_dir / "kanso-sync-desktop-activation.py", _SESSION_STUB_LOGGER)
        write_exec(self.lib_dir / "kanso-migrate-user-config.py", _SESSION_STUB_LOGGER)

        for tool in ("chrt", "renice"):
            write_exec(
                self.stub_bin / tool,
                '#!/usr/bin/env bash\n'
                'echo "${0##*/} $*" >> "${STUB_DIR}/calls.log"\n'
                f'exit "${{STUB_{tool.upper()}_EXIT:-0}}"\n',
            )
        self.card = self.tmp / "card0"
        self.card.touch()
        (self.tmp / "cmdline").touch()
        text = SESSION_CLI.read_text(encoding="utf-8")
        replacements = {
            "/proc/cmdline": str(self.tmp / "cmdline"),
            "/dev/dri/card*": str(self.tmp / "card*"),
            "/etc/environment.d/50-kanso.conf": str(self.tmp / "missing-50-kanso.conf"),
            "/usr/lib/kanso/kanso-sync-desktop-activation.py": str(self.lib_dir / "kanso-sync-desktop-activation.py"),
            "/usr/lib/kanso/kanso-migrate-user-config.py": str(self.lib_dir / "kanso-migrate-user-config.py"),
            "/usr/lib/kanso/kanso-greeter-input.py": str(self.lib_dir / "kanso-greeter-input.py"),
            "/usr/bin/wayfire": str(self.stub_bin / "wayfire"),
        }
        for old, new in replacements.items():
            self.assertIn(old, text)
            text = text.replace(old, new)
        self.script = self.tmp / "kanso-session"
        self.script.write_text(text, encoding="utf-8")
        self.addCleanup(self._kill_wayfire_stub)

    def _env(self, **extra: str) -> dict[str, str]:
        env = {
            "PATH": f"{self.stub_bin}:/usr/bin:/bin",
            "HOME": str(self.tmp / "home"),
            "XDG_RUNTIME_DIR": str(self.tmp / "run"),
            "STUB_DIR": str(self.stub_dir),
            "LC_ALL": "C",
        }
        env.update(extra)
        return env

    def _kill_wayfire_stub(self) -> None:
        pid_file = self.stub_dir / "wayfire.pid"
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text(encoding="utf-8").strip()), 9)
            except (ProcessLookupError, ValueError):
                pass

    def _calls(self) -> list[str]:
        return (self.stub_dir / "calls.log").read_text(encoding="utf-8").splitlines()

    def _start_and_wait_ready(self) -> subprocess.Popen[str]:
        import time

        proc = subprocess.Popen(
            ["bash", str(self.script)],
            env=self._env(),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
            preexec_fn=_reset_session_signals,
        )
        deadline = time.monotonic() + 3.0
        while not (self.stub_dir / "wayfire.pid").exists():
            if proc.poll() is not None or time.monotonic() > deadline:
                proc.kill()
                self.fail(f"stub wayfire never started (rc={proc.poll()}): {proc.communicate()[1]}")
            time.sleep(0.02)
        return proc

    def _assert_cleanup_ran_once(self) -> None:
        calls = self._calls()
        self.assertEqual(calls.count("systemctl --user stop kanso-session.target graphical-session.target"), 1, calls)
        self.assertEqual(
            sum(1 for c in calls if c.startswith("systemctl --user unset-environment WAYLAND_DISPLAY")), 1, calls
        )
        self.assertIn("systemctl --user reset-failed", calls)

    def _assert_wayfire_dead(self) -> None:
        pid = int((self.stub_dir / "wayfire.pid").read_text(encoding="utf-8").strip())
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)

    def _signal_roundtrip(self, sig: int, expected_rc: int, expected_name: str) -> None:
        proc = self._start_and_wait_ready()
        proc.send_signal(sig)
        try:
            _, stderr = proc.communicate(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()
            self.fail("kanso-session did not exit after signal")
        self.assertEqual(proc.returncode, expected_rc, msg=stderr)
        signals = (self.stub_dir / "wayfire.signals").read_text(encoding="utf-8").split()
        self.assertEqual(signals, [expected_name])
        self._assert_cleanup_ran_once()
        self._assert_wayfire_dead()

    def test_sigterm_is_forwarded_to_wayfire_and_cleanup_runs_once(self) -> None:
        self._signal_roundtrip(15, 143, "TERM")
        calls = self._calls()
        self.assertIn("systemd-cat -t kanso-session -- " + str(self.stub_bin / "wayfire"), calls)
        self.assertEqual(calls.count("kanso-migrate-user-config.py --quiet"), 1, calls)
        self.assertEqual(calls.count("kanso-sync-desktop-activation.py --quiet"), 1, calls)
        self.assertLess(calls.index("kanso-migrate-user-config.py --quiet"), calls.index("systemctl --user reset-failed"))

    def test_sighup_is_forwarded_to_wayfire_and_cleanup_runs_once(self) -> None:
        self._signal_roundtrip(1, 129, "HUP")

    def test_wayfire_exit_code_is_propagated_with_single_cleanup(self) -> None:
        proc = subprocess.run(
            ["bash", str(self.script)],
            env=self._env(STUB_WAYFIRE_EXIT="3"),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        self.assertEqual(proc.returncode, 3, msg=proc.stderr)
        self._assert_cleanup_ran_once()

    def test_greeter_session_execs_wayfire_without_user_hooks(self) -> None:
        proc = subprocess.run(
            ["bash", str(self.script), "-c", "/etc/greetd/kanso-wayfire-greeter.ini"],
            env=self._env(STUB_WAYFIRE_EXIT="0"),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        calls = self._calls()
        self.assertFalse(any(c.startswith("kanso-migrate-user-config.py") for c in calls), calls)
        self.assertFalse(any(c.startswith("kanso-sync-desktop-activation.py") for c in calls), calls)
        self.assertFalse(any(c.startswith("systemctl") for c in calls), calls)
        self.assertEqual(
            (self.stub_dir / "wayfire.args").read_text(encoding="utf-8").strip(),
            "-c /etc/greetd/kanso-wayfire-greeter.ini",
        )

    def test_greeter_session_uses_rendered_config(self) -> None:
        config = self.tmp / "runtime greeter.ini"
        config.touch()
        helper = self.lib_dir / "kanso-greeter-input.py"
        helper.write_text(f'#!/bin/sh\n[ "$1" = render ] && echo "{config}"\n')
        helper.chmod(0o755)
        proc = subprocess.run(
            ["bash", str(self.script), "-c", "/etc/greetd/kanso-wayfire-greeter.ini"],
            env=self._env(STUB_WAYFIRE_EXIT="0"),
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertEqual((self.stub_dir / "wayfire.args").read_text().strip(), f"-c {config}")

    def test_interactive_session_elevates_wayfire_with_reset_on_fork(self) -> None:
        calls = self._run_scheduled_session()
        sched = next(c for c in calls if c.startswith("chrt "))
        self.assertRegex(sched, r"^chrt --other --reset-on-fork --pid 0 [0-9]+$")
        self.assertIn("renice --priority -10 --pid " + sched.split()[-1], calls)

    def test_interactive_session_falls_back_when_chrt_denied(self) -> None:
        calls = self._run_scheduled_session(STUB_CHRT_EXIT="1")
        self.assertTrue(any(c.startswith("chrt ") for c in calls))
        self.assertFalse(any(c.startswith("renice ") for c in calls))

    def test_renice_denial_does_not_block_login(self) -> None:
        calls = self._run_scheduled_session(STUB_RENICE_EXIT="1")
        self.assertTrue(any(c.startswith("renice ") for c in calls))

    def test_software_renderer_skips_priority_changes(self) -> None:
        self.card.unlink()
        calls = self._run_scheduled_session()
        self.assertFalse(any(c.startswith(("chrt ", "renice ")) for c in calls))

    def _run_scheduled_session(self, **extra: str) -> list[str]:
        proc = subprocess.run(
            ["bash", str(self.script)],
            env=self._env(STUB_WAYFIRE_EXIT="0", **extra),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        calls = self._calls()
        self.assertIn("systemd-cat -t kanso-session -- " + str(self.stub_bin / "wayfire"), calls)
        return calls


if __name__ == "__main__":
    unittest.main()
