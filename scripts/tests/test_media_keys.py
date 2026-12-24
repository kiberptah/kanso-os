#!/usr/bin/env python3
"""Unit and contract tests for Kanso OS hardware/Fn media keys and volume OSD sync."""

from __future__ import annotations

import ctypes
import json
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
                "KANSO_PACTL_BIN": str(self.bin_dir / "pactl"),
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

    def _players(self, **states):
        folder = self.root / "players"
        folder.mkdir(exist_ok=True)
        self.env["PLAYERS"] = str(folder)
        for player, state in states.items():
            (folder / player).write_text(state)
        (folder / "list").write_text("\n".join(states) + "\n")
        _write_exe(self.bin_dir / "playerctl", r"""#!/usr/bin/env bash
set -eu
if [[ $1 == -l ]]; then cat "$PLAYERS/list"; exit; fi
file="$PLAYERS/$2"
if [[ $3 == status ]]; then
    if [[ -f $file.offline ]]; then exec sleep 30; fi
    cat "$file"
    exit
fi
if [[ $3 == metadata ]]; then cat "$file.title"; exit; fi
printf 'playerctl:%s\n' "$*" >> "$KANSO_CALL_LOG"
if [[ -f $file.fail ]]; then exit 1; fi
if [[ -f $file.ignore ]]; then exit 0; fi
if [[ -f $file.hang ]]; then exec sleep 30; fi
if [[ -f $file.slow ]]; then sleep .08; fi
case "$3" in
    pause) echo Paused > "$file";;
    play) echo Playing > "$file";;
    stop)
        if [[ -f $file.title ]]; then
            echo Current > "$file.title"
            echo Playing > "$file"
        else
            echo Stopped > "$file"
        fi;;
esac
""")
        return folder

    def test_mpris_prefers_playing_player_and_remembers_last_controlled_for_resume(self) -> None:
        self._players(**{"firefox.instance_1_97": "Paused", "mpv.instance_200": "Playing"})
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p mpv.instance_200 pause"])
        self.log_file.unlink()
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p mpv.instance_200 play"])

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

    def test_pause_audible_first_then_remaining_then_resume_last(self):
        self._players(idle="Paused", quiet="Playing", mpv="Playing")
        (self.runtime / "kanso-media-last-player").write_text("quiet")
        streams = [
            {"corked": corked, "mute": muted, "volume": {"left": {"value": volume}},
             "properties": {"application.process.binary": app}}
            for app, corked, muted, volume in [
                ("quiet", True, False, 100), ("quiet", False, True, 100),
                ("quiet", False, False, 0), ("mpv", False, False, 100),
            ]
        ]
        _write_exe(self.bin_dir / "pactl", f"#!/usr/bin/env bash\necho '{json.dumps(streams)}'\n")
        for _ in range(3):
            self._run("play-pause")
        self.assertEqual(self._calls(), [
            "playerctl:-p mpv pause", "playerctl:-p quiet pause", "playerctl:-p quiet play",
        ])

    def test_match_audio_title_between_browser_sessions(self):
        directory = self._players(**{"firefox.one": "Playing", "firefox.two": "Playing"})
        (directory / "firefox.one.title").write_text("First")
        (directory / "firefox.two.title").write_text("Second")
        _write_exe(self.bin_dir / "pactl", """#!/usr/bin/env bash
echo '[{"corked":false,"mute":false,"volume":{"mono":{"value":42}},
        "properties":{"application.name":"Firefox","media.name":"Second"}}]'
""")
        self._run("pause")
        self.assertEqual(self._calls(), ["playerctl:-p firefox.two pause"])

    def test_skip_unresponsive_rejected_and_ignored_players(self):
        directory = self._players(offline="Playing", reject="Playing", stuck="Playing",
                                  ignored="Playing", ok="Playing", idle="Paused")
        for marker in ("offline.offline", "reject.fail", "stuck.hang", "ignored.ignore"):
            (directory / marker).touch()
        self._run("play-pause")
        self.assertEqual(self._calls(), [f"playerctl:-p {p} pause"
                                         for p in ("reject", "stuck", "ignored", "ok")])
        self.assertEqual((self.runtime / "kanso-media-last-player").read_text(), "ok\n")

    def test_telegram_then_stale_firefox_controller(self):
        firefox = "firefox.instance_1"
        telegram = "org.telegram.desktop._123"
        folder = self._players(**{firefox: "Playing", telegram: "Playing"})
        (folder / f"{firefox}.title").write_text("Old")
        last = self.runtime / "kanso-media-last-player"
        last.write_text(telegram)
        _write_exe(self.bin_dir / "pactl", """#!/usr/bin/env bash
if grep -q Current "$PLAYERS/firefox.instance_1.title" && grep -q Paused "$PLAYERS/firefox.instance_1"; then
    echo '[]'
else
    echo '[{"corked":false,"mute":false,"volume":{"mono":{"value":42}},
            "properties":{"application.name":"Firefox","media.name":"Current - YouTube"}},
           {"corked":true,"properties":{"application.name":"Firefox","media.name":"Old - YouTube"}},
           {"corked":false,"mute":false,"volume":{"mono":{"value":42}},
            "properties":{"application.name":"Telegram Desktop"}}]'
fi
""")
        self._run("play-pause")
        self.assertEqual(self._calls(), [f"playerctl:-p {telegram} pause"])
        self._run("play-pause")
        self.assertEqual(self._calls()[1:], [
            f"playerctl:-p {firefox} pause", f"playerctl:-p {firefox} stop",
            f"playerctl:-p {firefox} pause",
        ])
        self.assertEqual((folder / firefox).read_text().strip(), "Paused")
        self.assertEqual((folder / telegram).read_text().strip(), "Paused")
        self.assertEqual(last.read_text().strip(), firefox)

    def test_lingering_telegram_stream_never_pauses_two_players_per_press(self):
        telegram = "org.telegram.desktop._123"
        directory = self._players(firefox="Playing", **{telegram: "Playing"})
        (directory / "firefox.title").write_text("Video")
        (directory / f"{telegram}.title").write_text("Song")
        last = self.runtime / "kanso-media-last-player"
        last.write_text(telegram)
        # Telegram changes MPRIS status before releasing its differently named
        # audio stream. Leave the stream open even across the next keypress.
        self._streams(self._stream("Telegram Desktop", "Output"),
                      self._stream("Firefox", "Video"))
        self._run("play-pause")
        self.assertEqual(self._calls(), [f"playerctl:-p {telegram} pause"])
        self.assertEqual(last.read_text().strip(), telegram)
        self.assertEqual((directory / "firefox").read_text(), "Playing")
        self._run("play-pause")
        self.assertEqual(self._calls(), [f"playerctl:-p {telegram} pause",
                                         "playerctl:-p firefox pause"])
        self.assertEqual(last.read_text().strip(), "firefox")
        self._streams()
        self._run("play-pause")
        self.assertEqual(self._calls()[-1], "playerctl:-p firefox play")

    def test_row_pause_accepts_status_transition_while_output_drains(self):
        directory = self._players(music="Playing")
        (directory / "music.title").write_text("Song")
        self._streams(self._stream("Music", "Output"))
        subprocess.run(["python3", HELPER.parents[1] / "lib/kanso/media-keys.py",
                        "row-pause", "music"], env=self.env, check=True, timeout=4)
        self.assertEqual(self._calls(), ["playerctl:-p music pause"])

    def test_conflicting_idle_controller_cannot_pause_another_app_on_same_press(self):
        directory = self._players(music="Playing", other="Playing")
        (directory / "music.title").write_text("Old")
        self._streams(self._stream("Music", "New"),
                      dict(self._stream("Music", "Old"), corked=True))
        self._run("play-pause")
        self.assertEqual(self._calls()[0], "playerctl:-p music pause")
        self.assertEqual((directory / "other").read_text(), "Playing")
        self.assertFalse((self.runtime / "kanso-media-last-player").exists())

    def test_firefox_retries_ignored_pause_once_only_for_matching_track(self):
        directory = self._players(firefox="Playing")
        (directory / "firefox.ignore").touch()
        self._streams(self._stream("Firefox", "Video"))
        for title, count in [("Video", 2), ("Other video", 1)]:
            with self.subTest(title=title):
                (directory / "firefox.title").write_text(title)
                self._run("play-pause")
                calls = self._calls()
                self.assertEqual(calls[:-1], ["playerctl:-p firefox pause"] * count)
                self.assertIn("Firefox did not pause", calls[-1])
                self.log_file.unlink()

    def test_closed_firefox_tab_with_only_a_different_paused_stream(self):
        folder = self._players(firefox="Playing")
        (folder / "firefox.title").write_text("Closed")
        self._streams(dict(self._stream("Firefox", "Open - YouTube"), corked=True))
        self._run("play-pause")
        self.assertEqual(len(self._calls()), 1)
        self.assertIn("open Firefox tab", self._calls()[0])
        self.assertFalse((self.runtime / "kanso-media-last-player").exists())
        self._players(firefox="Playing", mpv="Paused")
        self._run("play-pause")
        self.assertEqual(self._calls()[1:], ["playerctl:-p mpv play"])

    def test_matching_or_muted_firefox_stream_keeps_controls(self):
        folder = self._players(firefox="Playing")
        (folder / "firefox.title").write_text("Open")
        self._streams(dict(self._stream("Firefox", "Open - YouTube"), corked=True))
        self._run("play-pause")
        self._players(firefox="Playing")
        self._streams(dict(self._stream("Firefox", "Other"), corked=True),
                      dict(self._stream("Firefox", "Open"), mute=True))
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p firefox pause"] * 2)

    def test_closed_tab_never_stops_or_resumes_a_different_source(self):
        directory = self._players(firefox="Paused", telegram="Paused")
        (directory / "firefox.title").write_text("Old")
        _write_exe(self.bin_dir / "pactl", """#!/usr/bin/env bash
echo '[{"corked":false,"mute":false,"volume":{"mono":{"value":42}},
        "properties":{"application.name":"Firefox","media.name":"Current - YouTube"}}]'
""")
        self._run("play-pause")
        self.assertEqual(self._calls()[0], "playerctl:-p firefox pause")
        self.assertEqual(len(self._calls()), 2)
        self.assertIn("Firefox did not pause", self._calls()[1])
        self.assertFalse((self.runtime / "kanso-media-last-player").exists())

    def test_firefox_row_warns_on_silent_play_and_stays_on_target(self):
        self._players(firefox="Paused", telegram="Playing")
        _write_exe(self.bin_dir / "pactl", "#!/usr/bin/env bash\necho '[]'\n")
        subprocess.run(["python3", HELPER.parents[1] / "lib/kanso/media-keys.py",
                        "row-play", "firefox"], env=self.env, check=True, timeout=4)
        self.assertEqual(self._calls()[0], "playerctl:-p firefox play")
        self.assertEqual(len(self._calls()), 2)
        self.assertIn("No audio from Firefox", self._calls()[1])

    @staticmethod
    def _stream(app, title, **props):
        return {"corked": False, "mute": False, "volume": {"mono": {"value": 42}},
                "properties": {"application.name": app, "media.name": title, **props}}

    def _streams(self, *streams, pause_stops_audio=False):
        (self.root / "streams").write_text(json.dumps(streams))
        self.env["PAUSE_STOPS_AUDIO"] = str(int(pause_stops_audio))
        _write_exe(self.bin_dir / "pactl", """#!/usr/bin/env bash
if [[ $PAUSE_STOPS_AUDIO == 1 ]] && grep -q ' pause$' "$KANSO_CALL_LOG" 2>/dev/null; then
    echo '[]'
else
    cat "$PLAYERS/../streams"
fi
""")

    def test_paused_controller_with_unrelated_audio_title_pauses_before_resume(self):
        for player, app in [("chromium.instance_3", "Google Chrome"),
                            ("org.telegram.desktop._123", "Telegram Desktop"),
                            ("music", "Music")]:
            with self.subTest(player=player):
                directory = self._players(other="Paused", **{player: "Paused"})
                (directory / f"{player}.title").write_text("Old")
                self._streams(self._stream(app, "Playback", **{
                    "media.title": "New", "application.process.binary": app.lower()}),
                    pause_stops_audio=True)
                self._run("play-pause")
                self._run("play-pause")
                self.assertEqual(self._calls(), [f"playerctl:-p {player} pause",
                                                 f"playerctl:-p {player} play"])
                self.log_file.unlink()

    def test_stale_audible_player_precedes_silent_playing_player(self):
        directory = self._players(other="Playing", music="Paused")
        (directory / "music.title").write_text("Old")
        self._streams(self._stream("Music", "New"), pause_stops_audio=True)
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p music pause"])

    def test_failed_stale_pause_never_stops_a_non_firefox_app(self):
        directory = self._players(music="Playing", other="Paused")
        (directory / "music.title").write_text("Old")
        self._streams(self._stream("Music", "New"),
                      dict(self._stream("Music", "Old"), corked=True))
        self._run("play-pause")
        self.assertEqual(self._calls()[0], "playerctl:-p music pause")
        self.assertEqual(len(self._calls()), 2)
        self.assertIn("Music did not pause", self._calls()[1])
        self.assertFalse((self.runtime / "kanso-media-last-player").exists())

    def test_ambiguous_or_generic_audio_never_overrides_metadata(self):
        directory = self._players(music="Paused", other="Paused")
        (directory / "music.title").write_text("Song")
        last = self.runtime / "kanso-media-last-player"
        stream = self._stream("Music", "New")
        for streams in [
            [stream, stream], [stream, self._stream("Music", "")],
            [self._stream("Music", "Artist - Song")], [self._stream("Music", "Music")],
            [self._stream("Music", "Playback")], [self._stream("Music", "/home/file")],
            [self._stream("Music", "https://example.org/")],
            [self._stream("Music", "Alert", **{"media.role": "event"})],
            [dict(stream, mute=True)], [dict(stream, corked=True)],
        ]:
            with self.subTest(streams=streams):
                (directory / "other").write_text("Paused")
                last.write_text("other")
                self._streams(*streams)
                self._run("play-pause")
                self.assertEqual(self._calls(), ["playerctl:-p other play"])
                self.log_file.unlink()

    def test_stale_widget_pause_stays_on_one_unambiguous_player(self):
        player = "music.instance1"
        directory = self._players(other="Playing", **{player: "Paused"})
        (directory / f"{player}.title").write_text("Old")
        self._streams(self._stream("Music", "New"), pause_stops_audio=True)
        cmd = ["python3", HELPER.parents[1] / "lib/kanso/media-keys.py", "row-pause", player]
        subprocess.run(cmd, env=self.env, check=True, timeout=4)
        self.assertEqual(self._calls(), [f"playerctl:-p {player} pause"])
        self.log_file.unlink()
        self._players(**{player: "Paused", "music.instance2": "Paused"})
        subprocess.run(cmd, env=self.env, check=True, timeout=4)
        self.assertEqual(self._calls(), [])
        self._run("play-pause")
        self.assertEqual(self._calls(), [f"playerctl:-p {player} play"])

    def test_failed_pause_never_plays_or_changes_history(self):
        directory = self._players(broken="Playing", idle="Paused")
        (directory / "broken.fail").touch()
        last = self.runtime / "kanso-media-last-player"
        last.write_text("idle\n")
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p broken pause"])
        self.assertEqual(last.read_text(), "idle\n")

    def test_unconfirmed_play_does_not_start_another_source(self):
        directory = self._players(first="Paused", second="Paused")
        (directory / "first.ignore").touch()
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p first play"])
        self.assertFalse((self.runtime / "kanso-media-last-player").exists())

    def test_unconfirmed_resume_does_not_capture_future_key_presses(self):
        telegram = "org.telegram.desktop._123"
        directory = self._players(**{"chromium": "Stopped", "firefox": "Paused", telegram: "Playing"})
        self._run("play-pause")
        last = self.runtime / "kanso-media-last-player"
        self.assertEqual(last.read_text().strip(), telegram)
        (directory / f"{telegram}.ignore").touch()
        self._run("play-pause")
        self.assertEqual(last.read_text().strip(), telegram)
        self._run("play-pause")
        self.assertEqual(self._calls(), [
            f"playerctl:-p {telegram} pause", f"playerctl:-p {telegram} play",
            "playerctl:-p firefox play",
        ])
        self.assertEqual(last.read_text().strip(), "firefox")

    def test_late_resume_is_paused_instead_of_starting_another_player(self):
        directory = self._players(first="Paused", second="Paused")
        marker = directory / "first.ignore"
        marker.touch()
        self._run("play-pause")
        marker.unlink()
        (directory / "first").write_text("Playing")
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p first play", "playerctl:-p first pause"])

    def test_missing_audio_data_uses_last_playing_player(self):
        self._players(first="Playing", second="Playing")
        (self.runtime / "kanso-media-last-player").write_text("second")
        _write_exe(self.bin_dir / "pactl", "#!/usr/bin/env bash\necho invalid\n")
        self._run("play-pause")
        self.assertEqual(self._calls(), ["playerctl:-p second pause"])

    def test_rapid_presses_serialize_before_reading_status(self):
        directory = self._players(first="Playing", second="Playing")
        (directory / "first.slow").touch()
        with subprocess.Popen([HELPER, "play-pause"], env=self.env) as first:
            self._run("play-pause")
            self.assertEqual(first.wait(timeout=3), 0)
        self.assertEqual(self._calls(), ["playerctl:-p first pause", "playerctl:-p second pause"])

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
        self.assertIn('${src}/lib/kanso/media-keys.py', dcfg)
        self.assertIn("'libpulse'", dcfg)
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
