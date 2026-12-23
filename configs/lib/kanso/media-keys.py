"""Select one MPRIS session per hardware media key press."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import suppress
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


PLAYERCTL = os.environ.get("KANSO_PLAYERCTL_BIN", "playerctl")
PACTL = os.environ.get("KANSO_PACTL_BIN", "pactl")
COMMANDS = {
    "prev": ("previous",),
    "seek-forward": ("position", "5+"),
    "seek-backward": ("position", "5-"),
}


def run(*args, timeout=0.45):
    """An empty reply is a successful command. None means failure or timeout."""
    try:
        return subprocess.run(args, check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              text=True, errors="replace", timeout=timeout).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return None


def status(player):
    return run(PLAYERCTL, "-p", player, "status")


def active_streams(idle_firefox=None):
    """Use running streams as a hint. MPRIS remains authoritative for playback."""
    raw = run(PACTL, "-f", "json", "list", "sink-inputs", timeout=0.2)
    streams = {}
    try:
        for stream in json.loads(raw or "[]"):
            props = stream["properties"]
            if stream["corked"] and idle_firefox is not None and any(
                props.get(field, "").casefold() == "firefox"
                for field in ("application.name", "application.process.binary")
            ):
                idle_firefox.add(tab_title(props.get("media.name", "")))
            if stream["corked"] or stream["mute"] or not any(
                channel["value"] > 0 for channel in stream["volume"].values()
            ):
                continue
            for field in ("application.name", "application.process.binary"):
                app = props.get(field, "").casefold()
                if app in ("chrome", "google chrome"):
                    app = "chromium"
                elif app in ("telegram desktop", "telegram-desktop", "org.telegram.desktop"):
                    app = "telegram"
                if app:
                    streams.setdefault(app, set()).add(props.get("media.name", ""))
    except (TypeError, ValueError, AttributeError, KeyError):
        return {}
    return streams


def app_name(player):
    parts = player.casefold().split(".")
    # The Flatpak service ends in an account identifier, not an app name.
    if parts[:3] == ["org", "telegram", "desktop"]:
        return "telegram"
    return parts[-1] if parts[0] in ("org", "com") else parts[0]


def rank_playing(players, last):
    if len(players) < 2:
        return players
    streams = active_streams()
    apps = Counter(map(app_name, players))

    def priority(player):
        app = app_name(player)
        titles = streams.get(app)
        # A browser may export several sessions for one application.
        exact = False
        if titles and apps[app] > 1:
            title = run(PLAYERCTL, "-p", player, "metadata", "xesam:title")
            exact = bool(title and title in titles)
        return bool(titles), exact, player == last

    return sorted(players, key=priority, reverse=True)


def confirmed(player, action):
    # Some players acknowledge a command before publishing the new status.
    for delay in (0, 0.04, 0.12):
        if delay:
            time.sleep(delay)
        state = status(player)
        if state is None:
            return False
        if action == "play" and state == "Playing":
            return True
        if action == "pause" and state in ("Paused", "Stopped"):
            return True
    return False


def tab_title(title):
    title = (title or "").removesuffix(" - YouTube").strip()
    if title.startswith("/") or title.casefold() in ("firefox", "audiostream"):
        return ""
    return title


def firefox_stream():
    idle = set()
    titles = active_streams(idle).get("firefox", set())
    if len(titles) != 1:
        return "", idle
    return tab_title(next(iter(titles))), idle


def pause_firefox(player, title):
    """Pause a uniquely identified tab, including a stale Firefox controller."""
    if run(PLAYERCTL, "-p", player, "pause") is None:
        return False
    for delay in (0.05, 0.12, 0.18):
        time.sleep(delay)
        if title != firefox_stream()[0]:
            return confirmed(player, "pause")
    # Firefox exposes one controller across tabs. Stop releases an already
    # paused controller, allowing the playing tab to become the MPRIS target.
    # Never send Stop to a playing, missing or ambiguous controller.
    current = tab_title(run(PLAYERCTL, "-p", player, "metadata", "xesam:title"))
    running, idle = firefox_stream()
    if (not current or current == title or current not in idle or running != title
            or status(player) != "Paused"):
        return False
    if run(PLAYERCTL, "-p", player, "stop") is None:
        return False
    for delay in (0.04, 0.10, 0.20):
        time.sleep(delay)
        if (status(player) == "Playing"
                and tab_title(run(PLAYERCTL, "-p", player, "metadata", "xesam:title")) == title
                and firefox_stream()[0] == title):
            if run(PLAYERCTL, "-p", player, "pause") is None:
                return False
            return confirmed(player, "pause") and firefox_stream()[0] != title
    return False


def firefox_feedback(message):
    run(os.environ.get("KANSO_NOTIFY_SEND_BIN", "notify-send"), "-a", "Kanso", "-t", "3500",
        "-h", "boolean:transient:true", "Firefox playback", message)


def firefox_row(action, player):
    """Keep widget commands scoped to the original Firefox instance."""
    players = (run(PLAYERCTL, "-l") or "").splitlines()
    if [p for p in players if app_name(p) == "firefox"] != [player]:
        return
    if action == "firefox-pause":
        title, _ = firefox_stream()
        if title and not pause_firefox(player, title):
            firefox_feedback("Firefox did not switch to the active video. Pause it in its tab.")
        return
    if status(player) != "Paused":
        return
    run(PLAYERCTL, "-p", player, "play")
    for delay in (0.15, 0.35, 1.0):
        time.sleep(delay)
        if "firefox" in active_streams():
            return
    firefox_feedback("No audio from Firefox. Start playback in the video tab.")


def dispatch(action, last, pending=""):
    """Return the confirmed target and any resume still awaiting confirmation."""
    players = (run(PLAYERCTL, "-l") or "").splitlines()
    if not players:
        return None, ""
    # A stuck player must not delay every other status query in turn.
    with ThreadPoolExecutor(max_workers=8) as pool:
        states = dict(zip(players, pool.map(status, players)))
    playing = [p for p in players if states[p] == "Playing"]
    paused = [p for p in players if states[p] == "Paused"]
    stopped = [p for p in players if states[p] == "Stopped"]

    # Decide once per key press. A failed pause must never turn into a play.
    browsers = [p for p in players if app_name(p) == "firefox"]
    firefox = browsers[0] if len(browsers) == 1 else None
    if not playing and firefox in paused and action in ("pause", "play-pause"):
        title, _ = firefox_stream()
        if title and title != tab_title(run(PLAYERCTL, "-p", firefox, "metadata", "xesam:title")):
            playing = [firefox]
    if action == "play-pause":
        action = "pause" if playing else "play"
    if action == "play":
        candidates = sorted(paused or stopped, key=lambda p: p != last)
        # Only advance on a new press, after checking for a delayed start.
        # Rotate rather than swapping the first two so a third player is reachable.
        if pending in candidates:
            start = candidates.index(pending) + 1
            candidates = candidates[start:] + candidates[:start]
    elif playing:
        candidates = rank_playing(playing, last)
    elif action == "pause":
        return None, ""
    else:
        # Transport keys such as seek still follow the last target after Stop.
        candidates = sorted(paused + stopped, key=lambda p: p != last)

    command = COMMANDS.get(action, (action,))
    for player in candidates:
        if player == firefox and action == "pause":
            title, _ = firefox_stream()
            if title:
                if pause_firefox(player, title):
                    return player, ""
                if len(candidates) == 1:
                    firefox_feedback("Firefox did not pause the active video. Pause it in its tab.")
                continue
        if run(PLAYERCTL, "-p", player, *command) is None:
            continue
        if action not in ("play", "pause") or confirmed(player, action):
            return player, ""
        if action == "play":
            # A slow start may still complete. Do not start a second player.
            return None, player
    return None, ""


def main(action):
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    path = os.environ.get("KANSO_MEDIA_LAST_PLAYER_FILE")
    if not path and not runtime:
        dispatch(action, "")
        return
    last_file = Path(path) if path else Path(runtime) / "kanso-media-last-player"
    try:
        lock = last_file.with_name(last_file.name + ".lock").open("a+")
    except OSError:
        dispatch(action, "")
        return
    with lock:
        # Wayfire starts one helper per press. Serialize the read/act/remember
        # sequence so quick presses see the preceding player's updated status.
        fcntl.flock(lock, fcntl.LOCK_EX)
        last = ""
        with suppress(OSError):
            last = last_file.read_text(errors="replace").strip()
        # Keep an unconfirmed attempt separate from the successful target
        # watched by sfwbar. This file is private to the serialized helpers.
        lock.seek(0)
        player, pending = dispatch(action, last, lock.read().strip())
        lock.truncate(0)
        if pending:
            lock.write(pending)
        if player:
            # Atomic replacement also triggers sfwbar's media-key preview.
            with tempfile.NamedTemporaryFile(mode="w", dir=last_file.parent, delete=False) as tmp:
                tmp.write(player + "\n")
            try:
                os.replace(tmp.name, last_file)
            finally:
                Path(tmp.name).unlink(missing_ok=True)


if __name__ == "__main__":
    if sys.argv[1] in ("firefox-pause", "firefox-play"):
        firefox_row(sys.argv[1], sys.argv[2])
    else:
        main(sys.argv[1])
