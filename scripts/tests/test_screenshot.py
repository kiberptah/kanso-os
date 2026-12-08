#!/usr/bin/env python3
"""Unit tests for kanso-screenshot workflow and patched slurp right-click cancel."""

from __future__ import annotations

import configparser
import hashlib
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
SCREENSHOT_BIN = REPO_ROOT / "configs" / "bin" / "kanso-screenshot"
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


class ScreenshotWorkflowTests(unittest.TestCase):
    def _build_env(
        self,
        tmp: Path,
        *,
        slurp_stdout: str = "10,20 300x200\n",
        slurp_exit: int = 0,
        notify_action: str = "",
        activation_token: str = "",
    ) -> tuple[dict[str, str], Path]:
        stubs = tmp / "stubs"
        stubs.mkdir(exist_ok=True)
        runtime = tmp / "runtime"
        runtime.mkdir(exist_ok=True)
        log = tmp / "events.log"

        slurp = _make_exec(
            stubs / "slurp",
            f"#!/usr/bin/env bash\nprintf '%s\\n' {slurp_stdout.strip()!r}\nexit {slurp_exit}\n",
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
        env.update(
            {
                "XDG_RUNTIME_DIR": str(runtime),
                "KANSO_SLURP_BIN": str(slurp),
                "KANSO_GRIM_BIN": str(grim),
                "KANSO_WL_COPY_BIN": str(wl_copy),
                "KANSO_NOTIFY_SEND_BIN": str(notify_send),
                "KANSO_SATTY_BIN": str(satty),
            }
        )
        return env, log

    def test_region_screenshot_copies_and_notifies_without_opening_satty(self) -> None:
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
            self.assertIn("grim:-g 10,20 300x200 ", events)
            self.assertIn("wl-copy:-t image/png:PNGDATA", events)
            self.assertIn("notify-send:", events)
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
            self.assertIn("wl-copy:-t image/png:PNGDATA", events)
            self.assertIn("satty:token=kanso-tok-123:--filename ", events)

    def test_region_screenshot_cancel_exits_cleanly_without_copy_or_notify(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            env, log = self._build_env(Path(td), slurp_stdout="", slurp_exit=1)
            proc = subprocess.run(
                [str(SCREENSHOT_BIN), "region"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse(log.exists())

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

    def test_wayfire_ini_and_desktop_config_wire_kanso_screenshot(self) -> None:
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.read_string(WAYFIRE_INI.read_text(encoding="utf-8"))
        self.assertEqual(parser["command"]["command_screenshot_region"], "kanso-screenshot region")
        self.assertEqual(parser["command"]["command_screenshot_full"], "kanso-screenshot full")
        pkgbuild = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn('install -Dm755 "${src}/bin/kanso-screenshot"', pkgbuild)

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
