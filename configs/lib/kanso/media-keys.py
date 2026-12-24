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


def audio_app(name):
    name = name.casefold()
    if name in ("chrome", "google chrome"):
        return "chromium"
    if name in ("telegram desktop", "telegram-desktop", "org.telegram.desktop"):
        return "telegram"
    return name


def clean_title(title):
    return (title or "").strip().removesuffix(" - YouTube")


def stream_title(props):
    """Mirror the panel's filter in playervolume.c. A stream label may be generic."""
    title = clean_title(props.get("media.title") or props.get("media.name"))
    labels = ("audiostream", "audio stream", "audio", "playback", "stream",
              props.get("application.name", "").casefold(),
              props.get("application.process.binary", "").casefold())
    if (title.startswith("/") or "://" in title or "\n" in title or "\r" in title
            or title.casefold() in labels):
        return ""
    return title


def same_track(name, title):
    name = clean_title(name)
    return bool(name and (name == title or title.endswith(" - " + name)
                          or title.startswith(name + " - ")))


def metadata(player):
    return run(PLAYERCTL, "-p", player, "metadata", "xesam:title")


def audio_streams():
    """Return active and corked stream titles by app. Count unnamed streams too."""
    raw = run(PACTL, "-f", "json", "list", "sink-inputs", timeout=0.2)
    active, idle = {}, {}
    try:
        for stream in json.loads(raw or "[]"):
            props = stream["properties"]
            if props.get("media.role") not in (None, "", "music", "video"):
                continue
            if stream["corked"]:
                target = idle
            elif not stream["mute"] and any(c["value"] > 0 for c in stream["volume"].values()):
                target = active
            else:
                # A muted running tab makes an idle Firefox title ambiguous.
                if "firefox" in (audio_app(props.get("application.name", "")),
                                 audio_app(props.get("application.process.binary", ""))):
                    idle.setdefault("firefox", []).append("")
                continue
            # The application and binary often name the very same stream.
            apps = {audio_app(props.get(field, ""))
                    for field in ("application.name", "application.process.binary")}
            title = stream_title(props)
            for app in apps - {""}:
                target.setdefault(app, []).append("" if audio_app(title) == app else title)
    except (TypeError, ValueError, AttributeError, KeyError):
        return {}, {}
    return active, idle


def single_title(streams, app):
    titles = streams.get(app, [])
    return titles[0] if len(titles) == 1 else ""


def app_name(player):
    parts = player.casefold().split(".")
    # The Flatpak service ends in an account identifier, not an app name.
    if parts[:3] == ["org", "telegram", "desktop"]:
        return "telegram"
    return parts[-1] if parts[0] in ("org", "com") else parts[0]


def rank_playing(players, last, streams, states):
    if len(players) < 2:
        return players
    apps = Counter(map(app_name, players))

    def priority(player):
        app = app_name(player)
        titles = streams.get(app)
        # A browser may export several sessions for one application.
        exact = False
        if titles and apps[app] > 1:
            name = metadata(player)
            exact = any(same_track(name, title) for title in titles)
        # A paused app can retain a running output briefly while it drains.
        return bool(titles), states[player] == "Playing", exact, player == last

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


def pause_stream(player, title, before):
    """Distinguish an actual pause from an already-paused stale controller."""
    if run(PLAYERCTL, "-p", player, "pause") is None:
        return False
    app = app_name(player)
    for delay in (0.05, 0.12, 0.18, 0.30):
        time.sleep(delay)
        active, idle = audio_streams()
        if title not in active.get(app, []):
            return confirmed(player, "pause")
    # Telegram can keep an output open after a successful pause. Trust an
    # actual status transition unless a separate idle track matches the
    # controller, leaving a different named track running.
    state = status(player)
    if before == "Playing" and state in ("Paused", "Stopped"):
        current = clean_title(metadata(player))
        if not current or same_track(current, title) or current not in idle.get(app, []):
            return True
    if player == "firefox" or player.startswith("firefox."):
        # A page can acknowledge Pause without acting on it. Retry only a
        # definite Pause on the same, still-playing track, never a toggle.
        if (before == state == "Playing" and single_title(active, app) == title
                and same_track(metadata(player), title) and unique_target(player)):
            return run(PLAYERCTL, "-p", player, "pause") is not None and confirmed(player, "pause")
        return recover_firefox(player, title)
    return False


def recover_firefox(player, title):
    # Firefox exposes one controller across tabs. Stop releases an already
    # paused controller, allowing the playing tab to become the MPRIS target.
    # Never send Stop to a playing, missing or ambiguous controller.
    current = clean_title(metadata(player))
    active, idle = audio_streams()
    if (not current or same_track(current, title) or current not in idle.get("firefox", [])
            or single_title(active, "firefox") != title or status(player) != "Paused"
            or not unique_target(player)):
        return False
    if run(PLAYERCTL, "-p", player, "stop") is None:
        return False
    for delay in (0.04, 0.10, 0.20):
        time.sleep(delay)
        if (status(player) == "Playing"
                and clean_title(metadata(player)) == title
                and single_title(audio_streams()[0], "firefox") == title):
            if run(PLAYERCTL, "-p", player, "pause") is None:
                return False
            return confirmed(player, "pause") and single_title(audio_streams()[0], "firefox") != title
    return False


def unique_target(player):
    players = (run(PLAYERCTL, "-l") or "").splitlines()
    return [p for p in players if app_name(p) == app_name(player)] == [player]


def feedback(player, message):
    app = app_name(player).capitalize()
    run(os.environ.get("KANSO_NOTIFY_SEND_BIN", "notify-send"), "-a", "Kanso", "-t", "3500",
        "-h", "boolean:transient:true", f"{app} playback", message.format(app=app))


def pause_failed(player):
    feedback(player, "{app} did not pause the active track. Pause it directly in the app.")


def stale_firefox(player, active, idle):
    """Only call for a unique controller. Silence alone proves nothing."""
    title = single_title(idle, "firefox")
    if app_name(player) != "firefox" or "firefox" in active or not title:
        return False
    current = clean_title(metadata(player))
    return bool(current and not same_track(current, title))


def resume_in_browser(player):
    feedback(player, "Resume playback in the open {app} tab to reconnect media controls.")


def row_command(action, player):
    """Recheck the widget's target after spawning. Never redirect a row click."""
    if not unique_target(player):
        return
    app = app_name(player)
    active, idle = audio_streams()
    if stale_firefox(player, active, idle):
        resume_in_browser(player)
        return
    title = single_title(active, app)
    if action == "row-pause":
        if title and not pause_stream(player, title, status(player)):
            pause_failed(player)
        return
    if status(player) != "Paused" or (title and not same_track(metadata(player), title)):
        return
    run(PLAYERCTL, "-p", player, "play")
    for delay in (0.15, 0.35, 1.0):
        time.sleep(delay)
        if app in audio_streams()[0]:
            return
    # Some players use a different name for their audio output or play remotely.
    # Only infer silence for a known output or the Firefox tab controller.
    if app in idle or app == "firefox":
        feedback(player, "No audio from {app}. Start playback directly in the app.")
    elif status(player) == "Paused":
        feedback(player, "{app} did not resume. Start playback directly in the app.")


def dispatch(action, last, pending=""):
    """Return the confirmed target and any resume still awaiting confirmation."""
    players = (run(PLAYERCTL, "-l") or "").splitlines()
    if not players:
        return None, ""
    # A stuck player must not delay every other status query in turn.
    with ThreadPoolExecutor(max_workers=8) as pool:
        states = dict(zip(players, pool.map(status, players)))
    counts = Counter(map(app_name, players))
    streams, idle = {}, {}
    if action in ("pause", "play-pause") or counts["firefox"] == 1 or list(states.values()).count("Playing") > 1:
        streams, idle = audio_streams()
    # Firefox exposes a browser-wide controller. Never send it a command
    # for a different paused tab, even when no other player is available.
    stale = next((p for p in players if counts["firefox"] == 1
                  and stale_firefox(p, streams, idle)), None)
    if stale:
        players.remove(stale)
    playing = [p for p in players if states[p] == "Playing"]
    paused = [p for p in players if states[p] == "Paused"]
    stopped = [p for p in players if states[p] == "Stopped"]

    # Decide once per key press. A failed pause must never turn into a play.
    titles = {}
    if action in ("pause", "play-pause"):
        for player in playing + paused:
            app = app_name(player)
            title = single_title(streams, app)
            if title and counts[app] == 1:
                titles[player] = title
                if states[player] == "Paused" and not same_track(metadata(player), title):
                    playing.append(player)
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
        candidates = rank_playing(playing, last, streams, states)
    elif action == "pause":
        return None, ""
    else:
        # Transport keys such as seek still follow the last target after Stop.
        candidates = sorted(paused + stopped, key=lambda p: p != last)

    if not candidates and stale:
        resume_in_browser(stale)
    command = COMMANDS.get(action, (action,))
    for player in candidates:
        title = titles.get(player)
        if action == "pause" and title and (
                states[player] == "Paused" or app_name(player) == "firefox"
                or not same_track(metadata(player), title)):
            if pause_stream(player, title, states[player]):
                return player, ""
            # Once a controller has actually changed state this press is
            # consumed, even if its stream could not be reconciled.
            changed = states[player] == "Playing" and status(player) in ("Paused", "Stopped")
            if changed or len(candidates) == 1:
                pause_failed(player)
                return None, ""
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
    if sys.argv[1] in ("row-pause", "row-play"):
        row_command(sys.argv[1], sys.argv[2])
    else:
        main(sys.argv[1])
