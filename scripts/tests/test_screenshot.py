#!/usr/bin/env python3
"""Unit tests for kanso-screenshot frozen-region workflow and native freeze package."""

from __future__ import annotations

import configparser
import hashlib
import os
import shutil
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SCREENSHOT_BIN = REPO_ROOT / "configs" / "bin" / "kanso-screenshot"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
FREEZE_PKGBUILD = REPO_ROOT / "packages" / "kanso-screenshot-freeze" / "PKGBUILD"
FREEZE_SRC = REPO_ROOT / "packages" / "kanso-screenshot-freeze" / "kanso-screenshot-freeze.c"
COPY_SRC = REPO_ROOT / "packages" / "kanso-screenshot-freeze" / "kanso-screenshot-copy.c"
BUILD_REPO_SH = REPO_ROOT / "scripts" / "build-repo.sh"
ARCHISO_PKGS = REPO_ROOT / "archiso" / "packages.x86_64"
SLURP_PKGBUILD = REPO_ROOT / "packages" / "slurp" / "PKGBUILD"
SLURP_PATCH = REPO_ROOT / "packages" / "slurp" / "right-click-cancel.patch"
SATTY_PKGBUILD = REPO_ROOT / "packages" / "satty" / "PKGBUILD"
SATTY_PATCH = REPO_ROOT / "packages" / "satty" / "kanso-scroll-zoom-and-maximize.patch"


def _make_exec(path: Path, content: str) -> Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


class ScreenshotWorkflowTests(unittest.TestCase):
    def _build_env(
        self,
        tmp: Path,
        *,
        slurp_stdout: str = "10,20 300x200\n",
        slurp_exit: int = 0,
        freeze_exit: int = 0,
        freeze_payload: str = "FROZENPNG",
        copy_exit: int = 0,
        no_freeze: bool = False,
        wayland_display: str | None = "wayland-test",
        notify_action: str = "",
        notify_id: str = "42",
        activation_token: str = "",
    ) -> tuple[dict[str, str], Path]:
        stubs = tmp / "stubs"
        stubs.mkdir(exist_ok=True)
        runtime = tmp / "runtime"
        runtime.mkdir(exist_ok=True)
        log = tmp / "events.log"

        _make_exec(
            stubs / "date",
            '#!/usr/bin/env bash\nexec /usr/bin/date -d "$TEST_CAPTURE_TIME" "$@"\n',
        )
        freeze = _make_exec(
            stubs / "kanso-screenshot-freeze",
            f"""#!/usr/bin/env bash
if [[ "${{1:-}}" == "--check" ]]; then
  printf '[OK] stub-freeze\\n'
  exit 0
fi
printf 'freeze:%s\\n' "$*" >> {str(log)!r}
out=""
while [[ $# -gt 0 ]]; do
  if [[ "$1" == "--output" ]]; then
    out="$2"
    shift 2
  else
    shift
  fi
done
if [[ {freeze_exit} -eq 0 && -n "$out" ]]; then
  printf '%s' {freeze_payload!r} > "$out"
fi
exit {freeze_exit}
""",
        )
        slurp = _make_exec(
            stubs / "slurp",
            f"""#!/usr/bin/env bash
printf 'slurp:%s\\n' "$*" >> {str(log)!r}
printf '%s\\n' {slurp_stdout.strip()!r}
exit {slurp_exit}
""",
        )
        grim = _make_exec(
            stubs / "grim",
            f"""#!/usr/bin/env bash
printf 'grim:%s\\n' "$*" >> {str(log)!r}
out="${{@: -1}}"
printf 'PNGDATA' > "$out"
""",
        )
        wl_copy = _make_exec(
            stubs / "wl-copy",
            f"""#!/usr/bin/env bash
data="$(cat)"
printf 'wl-copy:%s:%s\\n' "$*" "$data" >> {str(log)!r}
""",
        )
        screenshot_copy = _make_exec(
            stubs / "kanso-screenshot-copy",
            f"""#!/usr/bin/env bash
if [[ "${{1:-}}" == "--check" ]]; then
  printf '[OK] stub-copy\\n'
  exit 0
fi
file_path=""
args=("$@")
for ((i=0; i<${{#args[@]}}; i++)); do
  if [[ "${{args[i]}}" == "--file" && $((i+1)) -lt ${{#args[@]}} ]]; then
    file_path="${{args[i+1]}}"
  fi
done
data=""
if [[ -n "$file_path" && -f "$file_path" ]]; then
  data="$(cat "$file_path")"
fi
printf 'screenshot-copy:%s:%s\\n' "$*" "$data" >> {str(log)!r}
exit {copy_exit}
""",
        )
        notifications = _make_exec(
            stubs / "kanso-notifications",
            f"""#!/usr/bin/env bash
printf 'kanso-notifications:%s\\n' "$*" >> {str(log)!r}
printf '{{"ok":true,"dismissed":0,"visible_toast_count":0}}\\n'
""",
        )
        notify_send = _make_exec(
            stubs / "notify-send",
            f"""#!/usr/bin/env bash
printf 'notify-send:%s\\n' "$*" >> {str(log)!r}
if [[ -n {notify_id!r} ]]; then
  for arg in "$@"; do
    if [[ "$arg" == --id-fd=* ]]; then
      id_fd="${{arg#--id-fd=}}"
      printf '%s\\n' {notify_id!r} >&"$id_fd" 2>/dev/null || true
    fi
  done
fi
if [[ -n {activation_token!r} ]]; then
  printf '%s' {activation_token!r} >&3
fi
if [[ -n {notify_action!r} ]]; then
  printf '%s\\n' {notify_action!r}
fi
""",
        )
        satty = _make_exec(
            stubs / "satty",
            f"""#!/usr/bin/env bash
printf 'satty:token=%s:%s\\n' "${{XDG_ACTIVATION_TOKEN:-}}" "$*" >> {str(log)!r}
""",
        )

        env = os.environ.copy()
        if wayland_display is None:
            env.pop("WAYLAND_DISPLAY", None)
        else:
            env["WAYLAND_DISPLAY"] = wayland_display
        if no_freeze:
            env["KANSO_SCREENSHOT_NO_FREEZE"] = "1"
        else:
            env.pop("KANSO_SCREENSHOT_NO_FREEZE", None)

        env.update(
            {
                "HOME": str(tmp / "test home"),
                "PATH": f"{stubs}{os.pathsep}{env['PATH']}",
                "TEST_CAPTURE_TIME": "2026-12-31 23:59:59",
                "XDG_RUNTIME_DIR": str(runtime),
                "KANSO_FREEZE_BIN": str(freeze),
                "KANSO_SLURP_BIN": str(slurp),
                "KANSO_GRIM_BIN": str(grim),
                "KANSO_WL_COPY_BIN": str(wl_copy),
                "KANSO_SCREENSHOT_COPY_BIN": str(screenshot_copy),
                "KANSO_NOTIFICATIONS_BIN": str(notifications),
                "KANSO_NOTIFY_SEND_BIN": str(notify_send),
                "KANSO_SATTY_BIN": str(satty),
            }
        )
        return env, log

    def test_monthly_saves_keep_rapid_captures_and_skip_existing_names(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, _ = self._build_env(Path(td))
            root = Path(env["HOME"]) / "Pictures" / "Screenshots"
            december = root / "2026-12"
            december.mkdir(parents=True)
            stem = "Screenshot 2026-12-31 23-59-59"
            original = december / f"{stem}.png"
            original.write_bytes(b"existing")
            os.utime(original, (1, 1))
            link = december / f"{stem} 2.png"
            link.symlink_to("missing")

            for mode in ("full", "region"):
                subprocess.run([str(SCREENSHOT_BIN), mode], env=env, check=True)
            env["TEST_CAPTURE_TIME"] = "2027-01-01 00:00:00"
            subprocess.run([str(SCREENSHOT_BIN), "full"], env=env, check=True)

            self.assertEqual(original.read_bytes(), b"existing")
            self.assertTrue(link.is_symlink())
            self.assertFalse(link.exists())
            self.assertEqual((december / f"{stem} 3.png").read_bytes(), b"PNGDATA")
            self.assertEqual((december / f"{stem} 4.png").read_bytes(), b"FROZENPNG")
            january = root / "2027-01" / "Screenshot 2027-01-01 00-00-00.png"
            self.assertEqual(january.read_bytes(), b"PNGDATA")
            self.assertEqual(stat.S_IMODE(january.stat().st_mode), 0o600)
            self.assertEqual(list(root.rglob(".screenshot.*")), [])
            self.assertEqual(list(Path(env["XDG_RUNTIME_DIR"]).rglob("*.png")), [])

    def test_failed_save_warns_and_keeps_clipboard_available(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td))
            pictures = Path(env["HOME"]) / "Pictures"
            pictures.parent.mkdir()
            pictures.write_bytes(b"existing")
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "full"], env=env, capture_output=True, text=True
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("could not save screenshot", proc.stderr)
            self.assertEqual(pictures.read_bytes(), b"existing")
            events = log.read_text(encoding="utf-8")
            self.assertIn(":PNGDATA", events)
            self.assertIn("Could not save in Pictures/Screenshots/2026-12", events)

    def test_region_screenshot_freezes_copies_and_notifies_without_opening_satty(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), notify_action="")
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertIn("freeze:--grim ", events)
            self.assertIn(" --slurp ", events)
            self.assertIn(" --output ", events)
            self.assertNotIn("grim:", events)
            self.assertNotIn("slurp:", events)
            self.assertIn("screenshot-copy:", events)
            self.assertIn("--mime image/png --notify-id-fd 5", events)
            self.assertIn(":FROZENPNG", events)
            self.assertNotIn("wl-copy:", events)
            self.assertIn("notify-send:", events)
            self.assertIn("--id-fd=6", events)
            self.assertIn("-A default=Annotate", events)
            self.assertNotIn("satty:", events)

    def test_region_screenshot_falls_back_to_wl_copy_when_native_copy_fails(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), copy_exit=1, notify_action="")
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertIn("screenshot-copy:", events)
            self.assertIn("wl-copy:-t image/png:FROZENPNG", events)
            self.assertIn("notify-send:", events)
            self.assertNotIn("--id-fd=", events)

    def test_region_screenshot_opens_satty_when_notification_clicked(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(
                Path(td),
                notify_action="default",
                activation_token="kanso-tok-123",
            )
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertIn("screenshot-copy:", events)
            self.assertIn(":FROZENPNG", events)
            saved = Path(env["HOME"]) / "Pictures/Screenshots/2026-12/Screenshot 2026-12-31 23-59-59.png"
            self.assertEqual(saved.read_bytes(), b"FROZENPNG")
            self.assertIn(f"string:image-path:{saved}", events)
            self.assertIn(f"satty:token=kanso-tok-123:--filename {saved}", events)

    def test_region_screenshot_freeze_cancel_exits_cleanly_without_fallback(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), freeze_exit=10)
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse((Path(env["HOME"]) / "Pictures").exists())
            events = log.read_text(encoding="utf-8")
            self.assertIn("freeze:", events)
            self.assertNotIn("slurp:", events)
            self.assertNotIn("grim:", events)
            self.assertNotIn("wl-copy:", events)
            self.assertNotIn("notify-send:", events)

    def test_region_screenshot_falls_back_to_live_slurp_when_freeze_fails(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), freeze_exit=1)
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertIn("freeze:", events)
            self.assertIn("slurp:", events)
            self.assertIn("grim:-g 10,20 300x200 ", events)
            self.assertIn("screenshot-copy:", events)
            self.assertIn(":PNGDATA", events)

    def test_region_screenshot_no_freeze_env_skips_freeze_and_cancel_works(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), no_freeze=True, slurp_stdout="", slurp_exit=1)
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse((Path(env["HOME"]) / "Pictures").exists())
            events = log.read_text(encoding="utf-8")
            self.assertNotIn("freeze:", events)
            self.assertIn("slurp:", events)
            self.assertNotIn("grim:", events)
            self.assertNotIn("wl-copy:", events)

    def test_check_mode_verifies_freeze_helper(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, _ = self._build_env(Path(td))
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "--check"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_full_screenshot_copies_and_opens_satty_only_on_click(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), notify_action="")
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "full"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertNotIn("freeze:", events)
            self.assertIn("grim:", events)
            self.assertIn("screenshot-copy:", events)
            self.assertIn(":PNGDATA", events)
            self.assertIn("notify-send:", events)
            self.assertNotIn("satty:", events)

        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(
                Path(td),
                notify_action="default",
                activation_token="full-tok-456",
            )
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "full"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            events = log.read_text(encoding="utf-8")
            self.assertIn("satty:token=full-tok-456:--filename ", events)

    def test_wayfire_ini_and_packaging_wire_native_freeze_helper(self) -> None:
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.read_string(WAYFIRE_INI.read_text(encoding="utf-8"))
        self.assertEqual(parser["command"]["command_screenshot_region"], "kanso-screenshot region")
        self.assertEqual(parser["command"]["command_screenshot_full"], "kanso-screenshot full")
        self.assertIn('!(app_id is "kanso-screenshot-freeze")', parser["blur"]["blur_by_default"])
        self.assertIn('app_id is "kanso-screenshot-freeze"', parser["pixdecor"]["ignore_views"])
        self.assertIn('!(app_id is "kanso-screenshot-freeze")', parser["animate"]["fade_enabled_for"])

        desktop_pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -Dm755 "${src}/bin/kanso-screenshot"', desktop_pkg)
        self.assertIn("'kanso-screenshot-freeze'", desktop_pkg)

        src_bytes = FREEZE_SRC.read_bytes()
        digest = hashlib.sha256(src_bytes).hexdigest()
        copy_bytes = COPY_SRC.read_bytes()
        copy_digest = hashlib.sha256(copy_bytes).hexdigest()
        freeze_pkg = FREEZE_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("pkgname=kanso-screenshot-freeze", freeze_pkg)
        self.assertIn(digest, freeze_pkg)
        self.assertIn(copy_digest, freeze_pkg)
        self.assertIn("kanso-screenshot-copy", freeze_pkg)
        self.assertIn("'wayland'", freeze_pkg)
        self.assertIn("'libpng'", freeze_pkg)

        self.assertIn("kanso-screenshot-freeze", BUILD_REPO_SH.read_text(encoding="utf-8"))
        self.assertIn("\nkanso-screenshot-freeze\n", ARCHISO_PKGS.read_text(encoding="utf-8"))

    def test_installed_native_freeze_binary_headless_modes(self) -> None:
        freeze_exe = shutil.which("kanso-screenshot-freeze")
        if not freeze_exe:
            self.skipTest("kanso-screenshot-freeze binary not installed on host")

        env = os.environ.copy()
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("DISPLAY", None)

        check = subprocess.run([freeze_exe, "--check"], env=env, capture_output=True, text=True, check=False)
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertIn("native zero-copy", check.stdout)

        dry = subprocess.run(
            [freeze_exe, "--dry-run", "--output", "/tmp/out.png"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn("[DRY-RUN] kanso-screenshot-freeze", dry.stdout)
        self.assertIn("output=/tmp/out.png", dry.stdout)

        selftest = subprocess.run(
            [freeze_exe, "--selftest"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(selftest.returncode, 0, selftest.stderr)
        self.assertIn("selftest passed", selftest.stdout)

        copy_exe = shutil.which("kanso-screenshot-copy")
        if copy_exe:
            copy_check = subprocess.run(
                [copy_exe, "--check"], env=env, capture_output=True, text=True, check=False
            )
            self.assertEqual(copy_check.returncode, 0, copy_check.stderr)
            self.assertIn("ext-data-control-v1", copy_check.stdout)
            copy_selftest = subprocess.run(
                [copy_exe, "--selftest"], env=env, capture_output=True, text=True, check=False
            )
            self.assertEqual(copy_selftest.returncode, 0, copy_selftest.stderr)
            self.assertIn("selftest passed", copy_selftest.stdout)

    def test_slurp_pkgbuild_and_right_click_cancel_patch_checksum(self) -> None:
        patch_bytes = SLURP_PATCH.read_bytes()
        digest = hashlib.sha256(patch_bytes).hexdigest()
        pkgbuild = SLURP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("right-click-cancel.patch", pkgbuild)
        self.assertIn(digest, pkgbuild)
        patch_text = patch_bytes.decode("utf-8")
        self.assertIn("button == BTN_RIGHT", patch_text)
        self.assertIn("button != BTN_LEFT", patch_text)
        self.assertIn("state->running = false;", patch_text)

    def test_satty_pkgbuild_and_scroll_zoom_maximize_patch(self) -> None:
        patch_bytes = SATTY_PATCH.read_bytes()
        digest = hashlib.sha256(patch_bytes).hexdigest()
        pkgbuild = SATTY_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("kanso-scroll-zoom-and-maximize.patch", pkgbuild)
        self.assertIn(digest, pkgbuild)
        self.assertNotIn("'libadwaita'", pkgbuild)
        patch_text = patch_bytes.decode("utf-8")
        self.assertIn("!me.modifier.contains(ModifierType::CONTROL_MASK)", patch_text)
        self.assertIn("root.maximize();", patch_text)
        self.assertIn("use relm4::gtk::gdk::ModifierType;", patch_text)


if __name__ == "__main__":
    unittest.main()
