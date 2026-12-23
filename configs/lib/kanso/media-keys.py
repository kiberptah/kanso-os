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


def active_streams():
    """Use running streams as a hint. MPRIS remains authoritative for playback."""
    raw = run(PACTL, "-f", "json", "list", "sink-inputs", timeout=0.2)
    streams = {}
    try:
        for stream in json.loads(raw or "[]"):
            if stream["corked"] or stream["mute"] or not any(
                channel["value"] > 0 for channel in stream["volume"].values()
            ):
                continue
            props = stream["properties"]
            for field in ("application.name", "application.process.binary"):
                app = props.get(field, "").casefold()
                if app in ("chrome", "google chrome"):
                    app = "chromium"
                if app:
                    streams.setdefault(app, set()).add(props.get("media.name", ""))
    except (TypeError, ValueError, AttributeError, KeyError):
        return {}
    return streams


def app_name(player):
    parts = player.casefold().split(".")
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
    main(sys.argv[1])
