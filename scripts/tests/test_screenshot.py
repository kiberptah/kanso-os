#!/usr/bin/env python3
"""Unit tests for kanso-screenshot frozen-region workflow and patched slurp/satty."""

from __future__ import annotations

import configparser
import hashlib
import importlib.machinery
import importlib.util
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SCREENSHOT_BIN = REPO_ROOT / "configs" / "bin" / "kanso-screenshot"
FREEZE_BIN = REPO_ROOT / "configs" / "bin" / "kanso-screenshot-freeze"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
SLURP_PKGBUILD = REPO_ROOT / "packages" / "slurp" / "PKGBUILD"
SLURP_PATCH = REPO_ROOT / "packages" / "slurp" / "right-click-cancel.patch"
SATTY_PKGBUILD = REPO_ROOT / "packages" / "satty" / "PKGBUILD"
SATTY_PATCH = REPO_ROOT / "packages" / "satty" / "kanso-scroll-zoom-and-maximize.patch"


def _make_exec(path: Path, content: str) -> Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def _load_freeze_module():
    loader = importlib.machinery.SourceFileLoader("kanso_screenshot_freeze", str(FREEZE_BIN))
    spec = importlib.util.spec_from_loader("kanso_screenshot_freeze", loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["kanso_screenshot_freeze"] = module
    loader.exec_module(module)
    return module


class ScreenshotWorkflowTests(unittest.TestCase):
    def _build_env(
        self,
        tmp: Path,
        *,
        slurp_stdout: str = "10,20 300x200\n",
        slurp_exit: int = 0,
        freeze_exit: int = 0,
        freeze_payload: str = "FROZENPNG",
        no_freeze: bool = False,
        wayland_display: str | None = "wayland-test",
        notify_action: str = "",
        activation_token: str = "",
    ) -> tuple[dict[str, str], Path]:
        stubs = tmp / "stubs"
        stubs.mkdir(exist_ok=True)
        runtime = tmp / "runtime"
        runtime.mkdir(exist_ok=True)
        log = tmp / "events.log"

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
        notify_send = _make_exec(
            stubs / "notify-send",
            f"""#!/usr/bin/env bash
printf 'notify-send:%s\\n' "$*" >> {str(log)!r}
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
                "XDG_RUNTIME_DIR": str(runtime),
                "KANSO_FREEZE_BIN": str(freeze),
                "KANSO_SLURP_BIN": str(slurp),
                "KANSO_GRIM_BIN": str(grim),
                "KANSO_WL_COPY_BIN": str(wl_copy),
                "KANSO_NOTIFY_SEND_BIN": str(notify_send),
                "KANSO_SATTY_BIN": str(satty),
            }
        )
        return env, log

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
            self.assertIn("wl-copy:-t image/png:FROZENPNG", events)
            self.assertIn("notify-send:", events)
            self.assertIn("-n accessories-screenshot", events)
            self.assertIn("-A default=Annotate", events)
            self.assertNotIn("satty:", events)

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
            self.assertIn("wl-copy:-t image/png:FROZENPNG", events)
            self.assertIn("satty:token=kanso-tok-123:--filename ", events)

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
            self.assertIn("wl-copy:-t image/png:PNGDATA", events)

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
            self.assertIn("wl-copy:-t image/png:PNGDATA", events)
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

    def test_wayfire_ini_and_desktop_config_wire_kanso_screenshot_and_freeze(self) -> None:
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.read_string(WAYFIRE_INI.read_text(encoding="utf-8"))
        self.assertEqual(parser["command"]["command_screenshot_region"], "kanso-screenshot region")
        self.assertEqual(parser["command"]["command_screenshot_full"], "kanso-screenshot full")
        self.assertIn('!(app_id is "kanso-screenshot-freeze")', parser["blur"]["blur_by_default"])
        self.assertIn('app_id is "kanso-screenshot-freeze"', parser["pixdecor"]["ignore_views"])
        self.assertIn('!(app_id is "kanso-screenshot-freeze")', parser["animate"]["fade_enabled_for"])

        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -Dm755 "${src}/bin/kanso-screenshot"', pkgbuild)
        self.assertIn('install -Dm755 "${src}/bin/kanso-screenshot-freeze"', pkgbuild)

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


class ScreenshotFreezeHelperTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load_freeze_module()

    def test_cli_check_and_dry_run_headless(self) -> None:
        env = os.environ.copy()
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("DISPLAY", None)

        check = subprocess.run(
            [sys.executable, str(FREEZE_BIN), "--check"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertIn("[OK] kanso-screenshot-freeze", check.stdout)

        dry = subprocess.run(
            [sys.executable, str(FREEZE_BIN), "--dry-run", "--output", "/tmp/out.png"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn("[DRY-RUN] kanso-screenshot-freeze", dry.stdout)
        self.assertIn("output=/tmp/out.png", dry.stdout)

    def test_parse_slurp_geometry(self) -> None:
        self.assertEqual(
            self.mod.parse_slurp_geometry("10,20 300x200\n"),
            self.mod.RegionRect(10, 20, 300, 200),
        )
        self.assertEqual(
            self.mod.parse_slurp_geometry("-400,-12 640x480"),
            self.mod.RegionRect(-400, -12, 640, 480),
        )
        self.assertIsNone(self.mod.parse_slurp_geometry(""))
        self.assertIsNone(self.mod.parse_slurp_geometry("10,20 0x100"))
        self.assertIsNone(self.mod.parse_slurp_geometry("garbage"))

    def test_layout_and_crop_single_hidpi_and_fractional(self) -> None:
        # 4K @ 2x scale (logical 1920x1080, captured 3840x2160)
        mon = self.mod.MonitorRect(0, 0, 1920, 1080, scale_factor=2)
        layout = self.mod.compute_capture_layout([mon], 3840, 2160)
        self.assertAlmostEqual(layout.scale_x, 2.0)
        self.assertAlmostEqual(layout.scale_y, 2.0)
        self.assertEqual(
            self.mod.compute_crop_rect(self.mod.RegionRect(100, 50, 200, 150), layout, 3840, 2160),
            (200, 100, 400, 300),
        )

        # 1080p @ 1.25x fractional scale (logical 1536x864, captured 1920x1080)
        frac = self.mod.MonitorRect(0, 0, 1536, 864, scale_factor=2)
        frac_layout = self.mod.compute_capture_layout([frac], 1920, 1080)
        self.assertAlmostEqual(frac_layout.scale_x, 1.25)
        self.assertAlmostEqual(frac_layout.scale_y, 1.25)
        self.assertEqual(
            self.mod.compute_crop_rect(self.mod.RegionRect(80, 40, 160, 80), frac_layout, 1920, 1080),
            (100, 50, 200, 100),
        )

    def test_layout_and_crop_multimonitor_with_negative_origin_and_clamping(self) -> None:
        left = self.mod.MonitorRect(-1920, 0, 1920, 1080, scale_factor=1)
        right = self.mod.MonitorRect(0, 0, 1920, 1080, scale_factor=2)
        # grim renders union 3840x1080 at max_scale=2 -> 7680x2160
        layout = self.mod.compute_capture_layout([left, right], 7680, 2160)
        self.assertEqual(layout.min_x, -1920)
        self.assertAlmostEqual(layout.scale_x, 2.0)
        self.assertEqual(self.mod.compute_monitor_source_rect(left, layout), (0.0, 0.0, 3840.0, 2160.0))
        self.assertEqual(self.mod.compute_monitor_source_rect(right, layout), (3840.0, 0.0, 3840.0, 2160.0))

        # Selection on left monitor at logical (-100, 100 200x50) spans seam onto right monitor
        crop = self.mod.compute_crop_rect(self.mod.RegionRect(-100, 100, 200, 50), layout, 7680, 2160)
        self.assertEqual(crop, (3640, 200, 400, 100))

        # Out-of-bounds selection is safely clamped inside the image
        clamped = self.mod.compute_crop_rect(self.mod.RegionRect(1900, 1070, 500, 500), layout, 7680, 2160)
        self.assertEqual(clamped, (7640, 2140, 40, 20))

    def test_lossless_ppm_crop_to_png(self) -> None:
        # Build a 4x4 P6 PPM where each pixel encodes (x*60, y*60, 128)
        w, h = 4, 4
        pixels = bytearray()
        for y in range(h):
            for x in range(w):
                pixels.extend((x * 60, y * 60, 128))
        ppm_bytes = f"P6\n{w} {h}\n255\n".encode("ascii") + bytes(pixels)

        with tempfile.TemporaryDirectory() as td:
            src = Path(td) / "capture.ppm"
            dst = Path(td) / "cropped.png"
            src.write_bytes(ppm_bytes)

            self.mod.crop_image_file_to_png(src, dst, (1, 2, 2, 2))
            self.assertTrue(dst.is_file())
            self.assertTrue(dst.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))

            import gi

            gi.require_version("GdkPixbuf", "2.0")
            from gi.repository import GdkPixbuf

            out = GdkPixbuf.Pixbuf.new_from_file(str(dst))
            self.assertEqual((out.get_width(), out.get_height()), (2, 2))
            data = out.get_pixels()
            stride = out.get_rowstride()
            nch = out.get_n_channels()
            # Top-left pixel of crop (1,2) must match original pixel (x=1, y=2) -> (60, 120, 128)
            self.assertEqual(tuple(data[0:3]), (60, 120, 128))
            # Bottom-right pixel of crop (2,3) must match original pixel (x=2, y=3) -> (120, 180, 128)
            off = stride + nch
            self.assertEqual(tuple(data[off : off + 3]), (120, 180, 128))


if __name__ == "__main__":
    unittest.main()
