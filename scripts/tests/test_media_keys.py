#!/usr/bin/env python3
"""Unit and contract tests for Kanso OS hardware/Fn media keys and volume OSD sync."""

from __future__ import annotations

import ctypes
import os
import re
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
HELPER = REPO_ROOT / "configs" / "bin" / "kanso-media-key"
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
ARCHISO_PKGS = REPO_ROOT / "archiso" / "packages.x86_64"
DESKTOP_CFG_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
SFWBAR_PKGBUILD = REPO_ROOT / "packages" / "sfwbar" / "PKGBUILD"
SFWBAR_PATCH = REPO_ROOT / "packages" / "sfwbar" / "volume-osd-external-sync.patch"


def _write_exe(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


class TestMediaKeysHelper(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin_dir = self.root / "bin"
        self.home = self.root / "home"
        self.config = self.home / ".config"
        self.runtime = self.root / "runtime"
        self.log_file = self.root / "calls.log"
        for d in (self.bin_dir, self.config / "kanso", self.runtime):
            d.mkdir(parents=True, exist_ok=True)

        self.env = dict(os.environ)
        self.env.update(
            {
                "HOME": str(self.home),
                "XDG_CONFIG_HOME": str(self.config),
                "XDG_RUNTIME_DIR": str(self.runtime),
                "KANSO_CALL_LOG": str(self.log_file),
                "KANSO_WPCTL_BIN": str(self.bin_dir / "wpctl"),
                "KANSO_PLAYERCTL_BIN": str(self.bin_dir / "playerctl"),
                "KANSO_BRIGHTNESSCTL_BIN": str(self.bin_dir / "brightnessctl"),
                "KANSO_NOTIFY_SEND_BIN": str(self.bin_dir / "notify-send"),
                "KANSO_GTK_LAUNCH_BIN": str(self.bin_dir / "gtk-launch"),
                "KANSO_XDG_MIME_BIN": str(self.bin_dir / "xdg-mime"),
                "KANSO_XDG_SETTINGS_BIN": str(self.bin_dir / "xdg-settings"),
                "KANSO_VOLUME_BIN": str(self.bin_dir / "kanso-volume"),
                "KANSO_FALLBACK_BROWSER": str(self.bin_dir / "firefox"),
            }
        )

        # Default stubs recording invocations
        for tool in ("wpctl", "notify-send", "gtk-launch", "kanso-volume", "firefox"):
            _write_exe(
                self.bin_dir / tool,
                f"#!/usr/bin/env bash\nprintf '%s:%s\\n' '{tool}' \"$*\" >> \"$KANSO_CALL_LOG\"\n",
            )

    def _run(self, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
        proc = subprocess.run(
            [str(HELPER), *args],
            env=self.env,
            capture_output=True,
            text=True,
            check=False,
            timeout=15,
        )
        if check:
            self.assertEqual(proc.returncode, 0, msg=f"stderr={proc.stderr!r} stdout={proc.stdout!r}")
        return proc

    def _calls(self) -> list[str]:
        if not self.log_file.exists():
            return []
        return self.log_file.read_text(encoding="utf-8").splitlines()

    def test_volume_keys_honor_over_amplification_and_ping_osd_trigger(self) -> None:
        trigger = self.runtime / "kanso-volume-osd.trigger"
        (self.config / "kanso" / "sound.ini").write_text("[sound]\nover_amplification = false\n", encoding="utf-8")

        self._run("vol-up")
        self.assertTrue(trigger.is_file())
        calls = self._calls()
        self.assertIn("wpctl:set-mute @DEFAULT_AUDIO_SINK@ 0", calls)
        self.assertIn("wpctl:set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+", calls)

        self.log_file.unlink()
        trigger.unlink()
        (self.config / "kanso" / "sound.ini").write_text("[sound]\nover_amplification = true\n", encoding="utf-8")
        self._run("vol-up")
        self.assertTrue(trigger.is_file())
        self.assertIn("wpctl:set-volume -l 1.5 @DEFAULT_AUDIO_SINK@ 5%+", self._calls())

        self.log_file.unlink()
        trigger.unlink()
        self._run("vol-down")
        self.assertTrue(trigger.is_file())
        self.assertEqual(self._calls(), ["wpctl:set-volume @DEFAULT_AUDIO_SINK@ 5%-"])

        self.log_file.unlink()
        trigger.unlink()
        self._run("vol-mute")
        self.assertTrue(trigger.is_file())
        self.assertEqual(self._calls(), ["wpctl:set-mute @DEFAULT_AUDIO_SINK@ toggle"])

    def test_mic_mute_toggles_source_and_notifies_state(self) -> None:
        state_file = self.root / "mic_state"
        state_file.write_text("Volume: 1.00 [MUTED]\n", encoding="utf-8")
        _write_exe(
            self.bin_dir / "wpctl",
            f"#!/usr/bin/env bash\n"
            f"printf 'wpctl:%s\\n' \"$*\" >> \"$KANSO_CALL_LOG\"\n"
            f"if [[ \"$1\" == 'get-volume' ]]; then cat '{state_file}'; fi\n",
        )

        self._run("mic-mute")
        calls = self._calls()
        self.assertIn("wpctl:set-mute @DEFAULT_AUDIO_SOURCE@ toggle", calls)
        self.assertTrue(any("Microphone muted" in c and "transient:true" in c for c in calls), calls)

        self.log_file.unlink()
        state_file.write_text("Volume: 1.00\n", encoding="utf-8")
        self._run("mic-mute")
        calls = self._calls()
        self.assertTrue(any("Microphone active" in c and "microphone-sensitivity-high-symbolic" in c for c in calls), calls)

    def test_mpris_prefers_playing_player_and_remembers_last_controlled_for_resume(self) -> None:
        status_dir = self.root / "players"
        status_dir.mkdir()
        (status_dir / "firefox.instance_1_97").write_text("Paused\n", encoding="utf-8")
        (status_dir / "mpv.instance_200").write_text("Playing\n", encoding="utf-8")
        _write_exe(
            self.bin_dir / "playerctl",
            f"#!/usr/bin/env bash\n"
            f"if [[ \"$1\" == '-l' ]]; then printf 'firefox.instance_1_97\\nmpv.instance_200\\n'; exit 0; fi\n"
            f"if [[ \"$1\" == '-p' && \"$3\" == 'status' ]]; then cat '{status_dir}/'\"$2\"; exit 0; fi\n"
            f"printf 'playerctl:%s\\n' \"$*\" >> \"$KANSO_CALL_LOG\"\n",
        )

        # 1. With firefox Paused and mpv Playing, play-pause targets mpv (the playing player).
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p mpv.instance_200 play-pause"])

        # 2. Now mpv is Paused too; pressing play-pause again resumes mpv (remembered last player), not firefox.
        (status_dir / "mpv.instance_200").write_text("Paused\n", encoding="utf-8")
        self.log_file.unlink()
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p mpv.instance_200 play-pause"])

        # 3. Verify next / prev / stop / seek-forward / seek-backward mapping.
        self.log_file.unlink()
        self._run("next")
        self._run("prev")
        self._run("stop")
        self._run("seek-forward")
        self._run("seek-backward")
        self.assertEqual(
            self._calls(),
            [
                "playerctl:-p mpv.instance_200 next",
                "playerctl:-p mpv.instance_200 previous",
                "playerctl:-p mpv.instance_200 stop",
                "playerctl:-p mpv.instance_200 position 5+",
                "playerctl:-p mpv.instance_200 position 5-",
            ],
        )

    def test_mpris_noop_when_no_players_running(self) -> None:
        _write_exe(
            self.bin_dir / "playerctl",
            "#!/usr/bin/env bash\nexit 1\n",
        )
        self._run("play-pause")
        self.assertEqual(self._calls(), [])

    def test_brightness_and_keyboard_backlight_steps_and_toggle(self) -> None:
        cur_kbd = self.root / "kbd_cur"
        cur_kbd.write_text("2\n", encoding="utf-8")
        _write_exe(
            self.bin_dir / "brightnessctl",
            f"#!/usr/bin/env bash\n"
            f"printf 'brightnessctl:%s\\n' \"$*\" >> \"$KANSO_CALL_LOG\"\n"
            f"if [[ \"$*\" == *'-c leds -m -l'* ]]; then printf 'tpacpi::kbd_backlight,leds,2,66%%,3\\n'; exit 0; fi\n"
            f"if [[ \"$*\" == *'-c backlight -m'* ]]; then printf 'intel_backlight,backlight,50,50%%,100\\n'; exit 0; fi\n"
            f"if [[ \"$*\" == *'get'* ]]; then cat '{cur_kbd}'; exit 0; fi\n"
            f"if [[ \"$*\" == *'max'* ]]; then printf '3\\n'; exit 0; fi\n"
            f"if [[ \"$*\" == *'-d tpacpi::kbd_backlight -m'* ]]; then\n"
            f"  v=$(cat '{cur_kbd}')\n"
            f"  printf 'tpacpi::kbd_backlight,leds,%s,%s%%,3\\n' \"$v\" $(( v * 100 / 3 ))\n"
            f"  exit 0\n"
            f"fi\n"
            f"if [[ \"$*\" == *'set 0'* ]]; then printf '0\\n' > '{cur_kbd}'; fi\n"
            f"if [[ \"$*\" == *'set 2'* ]]; then printf '2\\n' > '{cur_kbd}'; fi\n",
        )

        self._run("bright-up")
        self._run("bright-down")
        calls = self._calls()
        self.assertIn("brightnessctl:-c backlight -q -n 1 set 5%+", calls)
        self.assertIn("brightnessctl:-c backlight -q -n 1 set 5%-", calls)
        self.assertTrue(any("display-brightness-symbolic" in c and "int:value:50" in c for c in calls), calls)

        # Keyboard backlight with max=3 steps by integer +1 / 1-, and toggle saves/restores level 2.
        self.log_file.unlink()
        self._run("kbd-bright-up")
        self._run("kbd-bright-down")
        self._run("kbd-bright-toggle")
        self._run("kbd-bright-toggle")
        kcalls = self._calls()
        self.assertIn("brightnessctl:-d tpacpi::kbd_backlight -q set +1", kcalls)
        self.assertIn("brightnessctl:-d tpacpi::kbd_backlight -q set 1-", kcalls)
        self.assertIn("brightnessctl:-d tpacpi::kbd_backlight -q set 0", kcalls)
        self.assertIn("brightnessctl:-d tpacpi::kbd_backlight -q set 2", kcalls)

    def test_consumer_app_launchers_and_open_media_fallback(self) -> None:
        _write_exe(self.bin_dir / "xdg-settings", "#!/usr/bin/env bash\nprintf 'firefox.desktop\\n'\n")
        _write_exe(
            self.bin_dir / "xdg-mime",
            "#!/usr/bin/env bash\n"
            "if [[ \"$3\" == 'audio/mpeg' ]]; then printf 'mpv.desktop\\n'; else printf 'thunderbird.desktop\\n'; fi\n",
        )

        self._run("open-browser")
        self._run("open-mail")
        self._run("open-media")
        self.assertEqual(
            self._calls(),
            [
                "gtk-launch:firefox.desktop",
                "gtk-launch:thunderbird.desktop",
                "kanso-volume:toggle",
            ],
        )

    def test_check_flag_validates_required_binaries(self) -> None:
        _write_exe(self.bin_dir / "playerctl", "#!/usr/bin/env bash\nexit 0\n")
        _write_exe(self.bin_dir / "brightnessctl", "#!/usr/bin/env bash\nexit 0\n")
        self._run("--check")

        (self.bin_dir / "playerctl").unlink()
        proc = self._run("--check", check=False)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("playerctl", proc.stderr)


class TestMediaKeysPackagingAndConfigContract(unittest.TestCase):
    def test_all_wayfire_ini_key_tokens_resolve_in_libevdev(self) -> None:
        try:
            evdev = ctypes.CDLL("libevdev.so.2")
        except OSError:
            self.skipTest("libevdev.so.2 unavailable on host")
        evdev.libevdev_event_code_from_name.argtypes = [ctypes.c_uint, ctypes.c_char_p]
        evdev.libevdev_event_code_from_name.restype = ctypes.c_int

        text = WAYFIRE_INI.read_text(encoding="utf-8")
        tokens = sorted(set(re.findall(r"\bKEY_[A-Z0-9_]+\b", text)))
        self.assertGreater(len(tokens), 20)
        invalid = [tok for tok in tokens if evdev.libevdev_event_code_from_name(1, tok.encode("ascii")) < 0]
        self.assertEqual(invalid, [], f"Invalid libevdev key names in wayfire.ini: {invalid}")

    def test_wayfire_ini_and_packages_wire_media_keys_and_mpris(self) -> None:
        wf = WAYFIRE_INI.read_text(encoding="utf-8")
        for expected in (
            "repeatable_binding_vol_up = KEY_VOLUMEUP",
            "command_vol_up = kanso-media-key vol-up",
            "repeatable_binding_vol_down = KEY_VOLUMEDOWN",
            "command_vol_down = kanso-media-key vol-down",
            "always_binding_vol_mute = KEY_MUTE",
            "command_vol_mute = kanso-media-key vol-mute",
            "always_binding_mic_mute = KEY_MICMUTE",
            "command_mic_mute = kanso-media-key mic-mute",
            "always_binding_media_play_pause = KEY_PLAYPAUSE",
            "command_media_play_pause = kanso-media-key play-pause",
            "always_binding_media_next = KEY_NEXTSONG",
            "always_binding_media_prev = KEY_PREVIOUSSONG",
            "always_binding_media_stop = KEY_STOPCD",
            "repeatable_binding_media_forward = KEY_FASTFORWARD",
            "repeatable_binding_media_rewind = KEY_REWIND",
            "binding_calc = KEY_CALC",
            "binding_browser = KEY_WWW | KEY_HOMEPAGE",
            "binding_files_key = KEY_FILE | KEY_COMPUTER",
            "binding_settings_key = KEY_CONFIG",
            "binding_search_key = KEY_SEARCH | KEY_ALL_APPLICATIONS",
            "binding_calendar_key = KEY_CALENDAR",
            "binding_lock_key = KEY_COFFEE",
        ):
            self.assertIn(expected, wf)

        iso_pkgs = set(ARCHISO_PKGS.read_text(encoding="utf-8").splitlines())
        self.assertIn("playerctl", iso_pkgs)
        self.assertIn("mpv-mpris", iso_pkgs)

        dcfg = DESKTOP_CFG_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("'playerctl'", dcfg)
        self.assertIn("'mpv-mpris'", dcfg)
        self.assertIn('${src}/bin/kanso-media-key', dcfg)
        self.assertTrue(os.access(HELPER, os.X_OK))

    def test_sfwbar_volume_osd_external_sync_patch_is_wired(self) -> None:
        pkgbuild = SFWBAR_PKGBUILD.read_text(encoding="utf-8")
        self.assertIn("'volume-osd-external-sync.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/volume-osd-external-sync.patch"', pkgbuild)

        patch = SFWBAR_PATCH.read_text(encoding="utf-8")
        for token in (
            "bar_volume_osd_init",
            "bar_volume_osd_show_active",
            "bar_find_audio_widget_for_output",
            "wayfire_workspaces_get_focused_output_name",
            "kanso-volume-osd.trigger",
            "BARVOLUMEOSD_MAX_PCT",
            "PA_SUBSCRIPTION_EVENT_NEW",
            "pa_cvolume_max",
        ):
            self.assertIn(token, patch)


if __name__ == "__main__":
    unittest.main()
