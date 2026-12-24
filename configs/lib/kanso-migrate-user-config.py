#!/usr/bin/env python3
"""Kanso OS — one-time per-user config migrations, run by kanso-session at login.

Migrations only touch values that still equal a previous Kanso default, never
customized values, and preserve every other byte of the file. Writes are atomic
(temp file in the target directory + os.replace) and follow symlinks so dotfile
repositories that symlink ~/.config/wayfire.ini keep their link.

Migrations:
  wayfire-altf4-close (kanso-desktop-config 0.1.0-165):
    [command] binding_kill_app = <alt> KEY_F4  ->  <super> <shift> KEY_Q
    [core]    close_top_view   = <super> KEY_Q ->  <super> KEY_Q | <alt> KEY_F4
    (Alt+F4 becomes a normal window close; force-kill moves to Super+Shift+Q.
    Alt+F4 is only added to close_top_view when no other binding still uses it.)
  gtk-live-theme-overlay (kanso-desktop-config 0.1.0-178):
    Moves Kanso's GTK3/GTK4 Acrylic overlay from ~/.config/gtk-{3.0,4.0}/gtk.css into
    ~/.config/kanso/gtk-{3.0,4.0}.css imported by ~/.local/share/themes/Kanso-{a,b}{,-dark},
    switches gtk-theme-name from adw-gtk3(-dark) to Kanso-a(-dark), and sets
    gtk-application-prefer-dark-theme=0 so running GTK apps (Thunar, Firefox, etc.)
    update Dark/Light mode and accent color live without restarting.
  wayfire-blur-opaque-views (kanso-desktop-config 0.1.0-183):
    Seeds [blur] opaque_views (derived from existing [window-rules] rule_media_opaque
    when present) and opaque_background_color (matching theme-state) so apps in
    Always Opaque Apps render 100% solid opaque instead of frosted Acrylic glass.
  dual-mode-material-v2 (kanso-desktop-config 0.1.0-187):
    Upgrades GTK A/B wrappers to two-layer (/etc/skel + user) token loading,
    migrates legacy alpha-stacking rules in ~/.config/kanso/gtk-{3.0,4.0}.css and
    ~/.config/sfwbar/sfwbar.config #CSS (preserving all custom layouts and rules),
    updates unmodified Kvantum Light tooltip SVG & Light Kvantum/Foot/tokens-light
    v1 defaults (strictly value-guarded and symlink-preserving).
  thunar-file-chooser (kanso-desktop-config 0.1.0-202):
    Prefer the Kanso Thunar portal wherever the file chooser still uses the
    old GTK default. Leave all other portal routes intact.
  wayfire-media-keys (kanso-desktop-config 0.1.0-212):
    Upgrade unmodified Kanso default volume/mic/brightness commands to
    kanso-media-key (honoring sound.ini over_amplification and waking the
    taskbar volume OSD), switch default mute/mic-mute to always_binding_ so
    they work on the lock screen, and seed missing MPRIS media playback,
    keyboard backlight, and Fn consumer keybindings without overwriting
    customized bindings.
  thunar-default-templates (kanso-desktop-config 0.1.0-222):
    Seed Kanso's default Thunar "Create Document" templates (such as
    "Text File.txt") from /usr/share/kanso/templates/ into the user's
    resolved XDG_TEMPLATES_DIR once, without overwriting existing templates
    or recreating templates the user later removes.
  thunar-colored-sidepane (kanso-desktop-config 0.1.0-224):
    Switch Thunar's default misc-symbolic-icons-in-sidepane from true to false
    once so existing users get Kanso's colored Papirus sidebar icons without
    overriding any later manual opt-in back to monochrome.

  wayfire-taskbar-flyouts (kanso-desktop-config 0.1.0-233):
    Leave animation of attached taskbar flyouts to sfwbar.
  thunar-neutral-selection (kanso-desktop-config 0.1.0-239):
    Replace stock accent-derived Thunar selection and hover colors in both palettes.
  wayfire-media-overlay:
    Import unclaimed Kanso Media shortcuts, enable performance sampling and
    update stock overlay filters.

A completed migration is recorded under $XDG_STATE_HOME/kanso/migrations/ so a
user who later reverts a value on purpose is never migrated again.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

MIGRATION_ALTF4 = "wayfire-altf4-close"
MIGRATION_GTK_LIVE_THEME = "gtk-live-theme-overlay"
MIGRATION_BLUR_OPAQUE = "wayfire-blur-opaque-views"
MIGRATION_DUAL_MODE_V2 = "dual-mode-material-v2"
MIGRATION_FILE_CHOOSER = "thunar-file-chooser"
MIGRATION_REMOVE_LAUNCH = "wayfire-remove-launch-feedback"
MIGRATION_FLYOUTS = "wayfire-taskbar-flyouts"
MIGRATION_MEDIA_KEYS = "wayfire-media-keys"
MIGRATION_MEDIA_OVERLAY = "wayfire-media-overlay"
MIGRATION_THUNAR_TEMPLATES = "thunar-default-templates"
MIGRATION_THUNAR_COLOR_SIDEPANE = "thunar-colored-sidepane"

DEFAULT_TEMPLATES_SHARE_DIR = Path("/usr/share/kanso/templates")

OLD_GTK3_CSS_SHA256 = "5b18ed7dfe86bc46fe4eeaf9b3105400e468e44c5b4137872bf37d47950a69a4"
OLD_GTK4_CSS_SHA256 = "009d046b43b558006ddbabcd90cd334d909e0177c393ead7b0c7e9e32a77550a"
OLD_KVANTUM_LIGHT_SVG_SHA256 = "540776cfe9e7e212e47572139f39d54eb33d1cb673677cc9a200d98ec4474518"

DEFAULT_OPAQUE_VIEWS = 'app_id contains "mpv" | app_id contains "imv" | app_id contains "firefox"'
OPAQUE_BG_DARK = "0.086 0.086 0.086 1.000"
OPAQUE_BG_LIGHT = "0.965 0.965 0.965 1.000"

OLD_KILL_APP = "<alt> KEY_F4"
NEW_KILL_APP = "<super> <shift> KEY_Q"
OLD_CLOSE_TOP_VIEW = "<super> KEY_Q"
NEW_CLOSE_TOP_VIEW = "<super> KEY_Q | <alt> KEY_F4"

_SECTION_RE = re.compile(rb"^\s*\[([^\]]+)\]\s*$")
_KEY_RE = re.compile(rb"^(?P<prefix>\s*(?P<key>[A-Za-z0-9_.-]+)\s*=[ \t]*)(?P<value>.*?)(?P<trail>[ \t]*)$")
_ALT_F4_RE = re.compile(r"<alt>\s*KEY_F4\b")
_KEY_TOKEN_RE = re.compile(r"\bKEY_[A-Z0-9_]+\b")

_MEDIA_COMMAND_UPGRADES: tuple[tuple[str, str, str], ...] = (
    ("command_vol_up", "wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+", "kanso-media-key vol-up"),
    ("command_vol_down", "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", "kanso-media-key vol-down"),
    ("command_vol_mute", "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle", "kanso-media-key vol-mute"),
    ("command_mic_mute", "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", "kanso-media-key mic-mute"),
    ("command_bright_up", "brightnessctl set 5%+", "kanso-media-key bright-up"),
    ("command_bright_down", "brightnessctl set 5%-", "kanso-media-key bright-down"),
)

_MEDIA_ALWAYS_BINDING_UPGRADES: tuple[tuple[str, str, str], ...] = (
    ("binding_vol_mute", "always_binding_vol_mute", "KEY_MUTE"),
    ("binding_mic_mute", "always_binding_mic_mute", "KEY_MICMUTE"),
)

_MEDIA_NEW_BINDINGS: tuple[tuple[str, str, str, str], ...] = (
    ("media_play_pause", "always_binding_", "KEY_PLAYPAUSE", "kanso-media-key play-pause"),
    ("media_play", "always_binding_", "KEY_PLAY | KEY_PLAYCD", "kanso-media-key play"),
    ("media_pause", "always_binding_", "KEY_PAUSECD", "kanso-media-key pause"),
    ("media_next", "always_binding_", "KEY_NEXTSONG", "kanso-media-key next"),
    ("media_prev", "always_binding_", "KEY_PREVIOUSSONG", "kanso-media-key prev"),
    ("media_stop", "always_binding_", "KEY_STOPCD", "kanso-media-key stop"),
    ("media_forward", "repeatable_binding_", "KEY_FASTFORWARD", "kanso-media-key seek-forward"),
    ("media_rewind", "repeatable_binding_", "KEY_REWIND", "kanso-media-key seek-backward"),
    ("kbd_bright_up", "repeatable_binding_", "KEY_KBDILLUMUP", "kanso-media-key kbd-bright-up"),
    ("kbd_bright_down", "repeatable_binding_", "KEY_KBDILLUMDOWN", "kanso-media-key kbd-bright-down"),
    ("kbd_bright_toggle", "binding_", "KEY_KBDILLUMTOGGLE", "kanso-media-key kbd-bright-toggle"),
    ("calc", "binding_", "KEY_CALC", "galculator"),
    ("browser", "binding_", "KEY_WWW | KEY_HOMEPAGE", "kanso-media-key open-browser"),
    ("mail", "binding_", "KEY_MAIL", "kanso-media-key open-mail"),
    ("media_app", "binding_", "KEY_MEDIA | KEY_PLAYER | KEY_AUDIO", "kanso-media-key open-media"),
    ("files_key", "binding_", "KEY_FILE | KEY_COMPUTER", "thunar"),
    ("settings_key", "binding_", "KEY_CONFIG", "kanso-settings"),
    ("search_key", "binding_", "KEY_SEARCH | KEY_ALL_APPLICATIONS", "kanso-launcher toggle"),
    ("calendar_key", "binding_", "KEY_CALENDAR", "kanso-calendar toggle"),
    ("lock_key", "binding_", "KEY_COFFEE", "kanso-lock"),
)


def _norm(value: str) -> str:
    return " ".join(value.split())


def _split_eol(line: bytes) -> tuple[bytes, bytes]:
    for eol in (b"\r\n", b"\n", b"\r"):
        if line.endswith(eol):
            return line[: -len(eol)], eol
    return line, b""


class _IniLines:
    """Byte-exact line model of an INI file with section tracking."""

    def __init__(self, data: bytes) -> None:
        self.lines = data.splitlines(keepends=True)

    def entries(self):
        section = ""
        for idx, raw in enumerate(self.lines):
            body, _eol = _split_eol(raw)
            sec = _SECTION_RE.match(body)
            if sec:
                section = sec.group(1).decode("utf-8", "replace").strip()
                continue
            stripped = body.lstrip()
            if not stripped or stripped[:1] in (b"#", b";"):
                continue
            match = _KEY_RE.match(body)
            if match:
                yield idx, section, match.group("key").decode("utf-8", "replace"), match

    def find(self, section: str, key: str):
        found = None
        for idx, sec, k, match in self.entries():
            if sec == section and k == key:
                found = (idx, match)
        return found

    def set_value(self, idx: int, match: re.Match[bytes], value: str) -> None:
        _body, eol = _split_eol(self.lines[idx])
        self.lines[idx] = match.group("prefix") + value.encode("utf-8") + match.group("trail") + eol

    def rename_key(self, idx: int, match: re.Match[bytes], new_key: str) -> None:
        _body, eol = _split_eol(self.lines[idx])
        old_key = match.group("key")
        prefix = match.group("prefix")
        new_prefix = prefix.replace(old_key, new_key.encode("utf-8"), 1)
        self.lines[idx] = new_prefix + match.group("value") + match.group("trail") + eol

    def insert_in_section(self, section: str, key: str, value: str) -> bool:
        sec_start = None
        sec_end = None
        for idx, raw in enumerate(self.lines):
            body, _eol = _split_eol(raw)
            sec = _SECTION_RE.match(body)
            if sec:
                name = sec.group(1).decode("utf-8", "replace").strip()
                if sec_start is not None:
                    sec_end = idx
                    break
                if name == section:
                    sec_start = idx
        if sec_start is None:
            return False
        if sec_end is None:
            sec_end = len(self.lines)
        insert_at = sec_end
        while insert_at > sec_start + 1 and not self.lines[insert_at - 1].strip():
            insert_at -= 1
        eol = b"\n"
        if insert_at > sec_start:
            _b, prev_eol = _split_eol(self.lines[insert_at - 1])
            if prev_eol:
                eol = prev_eol
            else:
                self.lines[insert_at - 1] += b"\n"
        self.lines.insert(insert_at, f"{key} = {value}".encode("utf-8") + eol)
        return True

    def data(self) -> bytes:
        return b"".join(self.lines)


def _extract_quoted_app_ids(rule: str) -> list[str]:
    return [m.group(1).strip() for m in re.finditer(r'"([^"]+)"', rule) if m.group(1).strip()]


def migrate_wayfire_blur_opaque_views(data: bytes, theme_mode: str = "dark") -> tuple[bytes, list[str]]:
    """Seed [blur] opaque_views and opaque_background_color when [blur] exists without them."""
    ini = _IniLines(data)
    changes: list[str] = []

    if ini.find("blur", "opaque_views") is None:
        opaque_expr = DEFAULT_OPAQUE_VIEWS
        rule = ini.find("window-rules", "rule_media_opaque")
        if rule is not None:
            ids = _extract_quoted_app_ids(rule[1].group("value").decode("utf-8", "replace"))
            if ids:
                opaque_expr = " | ".join(f'app_id contains "{app_id}"' for app_id in ids)
        if ini.insert_in_section("blur", "opaque_views", opaque_expr):
            changes.append(f"[blur] opaque_views = {opaque_expr}")

    if ini.find("blur", "opaque_background_color") is None:
        bg_val = OPAQUE_BG_LIGHT if theme_mode.strip().lower() == "light" else OPAQUE_BG_DARK
        if ini.insert_in_section("blur", "opaque_background_color", bg_val):
            changes.append(f"[blur] opaque_background_color = {bg_val}")

    return ini.data(), changes


def migrate_wayfire_altf4(data: bytes) -> tuple[bytes, list[str]]:
    """Return (new_data, change descriptions) for the Alt+F4 close/kill migration."""
    ini = _IniLines(data)
    changes: list[str] = []

    kill = ini.find("command", "binding_kill_app")
    if kill is not None:
        idx, match = kill
        if _norm(match.group("value").decode("utf-8", "replace")) == OLD_KILL_APP:
            ini.set_value(idx, match, NEW_KILL_APP)
            changes.append(f"[command] binding_kill_app: {OLD_KILL_APP} -> {NEW_KILL_APP}")

    close = ini.find("core", "close_top_view")
    if close is not None:
        idx, match = close
        if _norm(match.group("value").decode("utf-8", "replace")) == OLD_CLOSE_TOP_VIEW:
            # Never create a duplicate Alt+F4 binding (e.g. a customized kill binding).
            conflict = any(
                _ALT_F4_RE.search(m.group("value").decode("utf-8", "replace"))
                for i, _sec, _k, m in ini.entries()
                if i != idx
            )
            if not conflict:
                ini.set_value(idx, match, NEW_CLOSE_TOP_VIEW)
                changes.append(f"[core] close_top_view: {OLD_CLOSE_TOP_VIEW} -> {NEW_CLOSE_TOP_VIEW}")

    return ini.data(), changes


def remove_wayfire_launch_feedback(data: bytes) -> tuple[bytes, list[str]]:
    """Remove the retired plugin from flat and continued lists, keeping custom entries."""
    ini = _IniLines(data)
    entry = ini.find("core", "plugins")
    if entry is None:
        return data, []
    first, match = entry
    token = re.compile(rb"(?<!\S)kanso-launch-feedback(?=\s|$)[ \t]*")
    for idx in range(first, len(ini.lines)):
        body, eol = _split_eol(ini.lines[idx])
        prefix = match.group("prefix") if idx == first else b""
        value = body[len(prefix):]
        continued = value.rstrip().endswith(b"\\")
        # Leave comments and similarly named plugins untouched.
        comment = re.search(rb"(?<!\S)[#;]", value)
        end = comment.start() if comment else len(value)
        updated, removed = token.subn(b"", value[:end])
        if removed:
            if idx != first and updated.strip() == b"\\" and not comment:
                ini.lines[idx] = b""
            elif idx != first and not updated.strip() and not comment:
                # The removed plugin was the last line of a continued list.
                prev = idx - 1
                while prev > first and not ini.lines[prev]:
                    prev -= 1
                head, _ = _split_eol(ini.lines[prev])
                ini.lines[prev] = head.rstrip()[:-1].rstrip() + eol
                ini.lines[idx] = b""
            else:
                value = updated + value[end:] if comment else updated.rstrip()
                ini.lines[idx] = prefix + value + eol
        if not continued:
            break
    result = ini.data()
    return result, ["[core] remove launch feedback plugin"] if result != data else []


def migrate_wayfire_flyouts(data: bytes) -> tuple[bytes, list[str]]:
    """Extend the shipped fade filter only. Keep custom compositor rules intact."""
    ini = _IniLines(data)
    entry = ini.find("animate", "fade_enabled_for")
    if entry:
        idx, match = entry
        value = match.group("value")
        # The default was shipped both as separate exclusions and with the
        # tooltip, overflow and backdrop exclusions grouped together.
        if hashlib.sha256(value).hexdigest() in {
            "a3625e925a0bf739330c9a0f27416f5b13629f95d5c21187c67fbf3f5e758ab1",
            "9c0f6911ab5b1a22d056f94e1d71570787698836369445f92e5bf63a9db9d12d",
            "0f01672a9c8c04b109efb415874ec2786a7370ee5d9daa54a060b6da2f11f17e",
            "4f7b70fb3b10644aea59bb1eb109a8cb7b09edca8ace976c2befa637a93d5451",
            "acb821a8bde2abae1a52830a8751ceb6880574eea778a9e6a6857aa4b13edbe0",
        }:
            ini.set_value(idx, match, value.decode() + ' & !(app_id is "kanso-extruded-flyout")')
            return ini.data(), ["[animate] fade_enabled_for excludes taskbar flyouts"]
    return data, []


def migrate_wayfire_media_keys(data: bytes) -> tuple[bytes, list[str]]:
    """Upgrade default volume/brightness commands and seed missing media/Fn bindings."""
    ini = _IniLines(data)
    changes: list[str] = []

    # Guard: only migrate real Kanso desktop [command] sections (never touch minimal/custom configs).
    kanso_markers = (
        "repeatable_binding_vol_up",
        "command_vol_up",
        "binding_vol_mute",
        "always_binding_vol_mute",
        "command_bright_up",
        "binding_launcher",
    )
    if not any(ini.find("command", marker) is not None for marker in kanso_markers):
        return data, changes

    for key, old_val, new_val in _MEDIA_COMMAND_UPGRADES:
        found = ini.find("command", key)
        if found is None:
            continue
        idx, match = found
        cur = _norm(match.group("value").decode("utf-8", "replace"))
        if cur == old_val:
            ini.set_value(idx, match, new_val)
            changes.append(f"[command] {key}: {old_val} -> {new_val}")

    for old_key, new_key, expected_val in _MEDIA_ALWAYS_BINDING_UPGRADES:
        if ini.find("command", new_key) is not None:
            continue
        found = ini.find("command", old_key)
        if found is None:
            continue
        idx, match = found
        cur = _norm(match.group("value").decode("utf-8", "replace"))
        if cur == expected_val:
            ini.rename_key(idx, match, new_key)
            changes.append(f"[command] {old_key} -> {new_key} ({expected_val})")

    used_keys: set[str] = set()
    for _i, _sec, _k, m in ini.entries():
        val = m.group("value").decode("utf-8", "replace")
        used_keys.update(_KEY_TOKEN_RE.findall(val))

    for suffix, prefix, binding_val, cmd_val in _MEDIA_NEW_BINDINGS:
        binding_keys = (
            f"binding_{suffix}",
            f"always_binding_{suffix}",
            f"repeatable_binding_{suffix}",
            f"release_binding_{suffix}",
        )
        cmd_key = f"command_{suffix}"
        if ini.find("command", cmd_key) is not None or any(
            ini.find("command", bk) is not None for bk in binding_keys
        ):
            continue
        new_tokens = set(_KEY_TOKEN_RE.findall(binding_val))
        if new_tokens & used_keys:
            continue
        bkey = f"{prefix}{suffix}"
        if ini.insert_in_section("command", bkey, binding_val):
            ini.insert_in_section("command", cmd_key, cmd_val)
            used_keys.update(new_tokens)
            changes.append(f"[command] {bkey} = {binding_val} -> {cmd_val}")

    return ini.data(), changes


def migrate_media_recording(data: bytes) -> tuple[bytes, list[str]]:
    """Give the floating recording indicator instant mapping without titlebars."""
    ini = _IniLines(data)
    changes = []
    for section, key, existing in (
        ("animate", "fade_enabled_for", b' & !(app_id is "kanso-media-shade")'),
        ("pixdecor", "ignore_views", b' | app_id is "kanso-media-shade"'),
    ):
        entry = ini.find(section, key)
        if not entry:
            continue
        value = entry[1].group("value")
        if existing in value and b'"kanso-media-recording"' not in value:
            addition = existing.replace(b"kanso-media-shade", b"kanso-media-recording")
            ini.set_value(*entry, value.replace(existing, existing + addition, 1).decode())
            changes.append(f"[{section}] {key} includes Kanso Media recording indicator")
    return ini.data(), changes


def migrate_media_shade(data: bytes) -> tuple[bytes, list[str]]:
    """Give the blurred backdrop the same instant mapping as the clear one."""
    ini = _IniLines(data)
    changes = []
    for section, key, existing in (
        ("animate", "fade_enabled_for", b' & !(app_id is "kanso-media-performance")'),
        ("pixdecor", "ignore_views", b' | app_id is "kanso-media-backdrop"'),
    ):
        entry = ini.find(section, key)
        if not entry:
            continue
        value = entry[1].group("value")
        if existing in value and b'"kanso-media-shade"' not in value:
            addition = re.sub(rb'kanso-media-[a-z]+', b'kanso-media-shade', existing)
            ini.set_value(*entry, value.replace(existing, existing + addition, 1).decode())
            changes.append(f"[{section}] {key} includes Kanso Media shade")
    return ini.data(), changes


def migrate_media_overlay(
    data: bytes, skel: Path = Path("/etc/skel/.config/wayfire.ini")
) -> tuple[bytes, list[str]]:
    """Import only unused regular bindings. WCM can rename a command's slot."""
    ini = _IniLines(data)
    commands = {_norm(m.group("value").decode(errors="replace").split("#", 1)[0])
                for _, sec, key, m in ini.entries() if sec == "command" and key.startswith("command_")}
    if not skel.is_file() or ("kanso-launcher toggle" not in commands and
                              not ini.find("command", "command_launcher")):
        return data, []
    defaults = _IniLines(skel.read_bytes())
    changes: list[str] = []
    for section, key in (("animate", "fade_enabled_for"), ("pixdecor", "ignore_views"),
                         ("blur", "blur_by_default")):
        current, stock = ini.find(section, key), defaults.find(section, key)
        if current and stock:
            updated = stock[1].group("value")
            media = rb' (?:& !\(app_id is "kanso-media[^"]*"\)|\| app_id is "kanso-media[^"]*")'
            old = re.sub(media, b"", updated)
            actual = current[1].group("value")
            if old != updated and actual == old:
                ini.set_value(*current, updated.decode())
                changes.append(f"[{section}] {key} includes Kanso Media")
            elif old != updated:
                # Earlier Kanso migrations grouped flyouts and added exclusions
                # in a different order. Keep that spelling and all legacy terms.
                normalized = actual
                if section == "animate":
                    normalized = normalized.replace(b'" | app_id is "', b'") & !(app_id is "')
                if section == "pixdecor":
                    normalized = normalized.replace(b' | app_id is "swaync"', b'')
                separator = b" | " if section == "pixdecor" else b" & "
                if sorted(normalized.split(separator)) == sorted(old.split(separator)):
                    extra = b"".join(re.findall(media, updated))
                    ini.set_value(*current, (actual + extra).decode())
                    changes.append(f"[{section}] {key} includes Kanso Media")

    def chord(value: bytes) -> frozenset[bytes]:
        return frozenset(re.findall(rb"<\w+>|KEY_\w+", value.upper()))

    logical = re.sub(rb"\\[ \t]*\r?\n", b" ", data)
    # WCM flattens and reorders the plugin list. Add the sampler to the
    # previous stock set only, leaving custom compositor setups untouched.
    def plugins(flat: bytes) -> set[bytes]:
        entry = _IniLines(flat).find("core", "plugins")
        return set(entry[1].group("value").split()) if entry else set()

    sampler = b"kanso-media-performance"
    stock_plugins = plugins(re.sub(rb"\\[ \t]*\r?\n", b" ", defaults.data()))
    current_plugins = plugins(logical)
    entry = ini.find("core", "plugins")
    if entry and sampler not in current_plugins and current_plugins | {sampler} == stock_plugins:
        first, _ = entry
        for i in range(first, len(ini.lines)):
            line = ini.lines[i]
            if b"ipc-rules" in line.split():
                if line.strip() == b"ipc-rules \\":
                    ini.lines.insert(i + 1, line.replace(b"ipc-rules", sampler))
                else:
                    ini.lines[i] = line.replace(b"ipc-rules", b"ipc-rules " + sampler, 1)
                changes.append("[core] enable Kanso Media performance sampling")
                break
            if not line.rstrip().endswith(b"\\"):
                break

    used = {chord(alt) for _, _, _, m in _IniLines(logical).entries()
            for alt in m.group("value").split(b"#", 1)[0].split(b"|")}
    for _, section, key, entry in defaults.entries():
        command = entry.group("value").decode()
        if section != "command" or not key.startswith("command_") or not command.startswith("kanso-media "):
            continue
        binding = "binding_" + key.removeprefix("command_")
        if command in commands or ini.find(section, key) or any(
                ini.find(section, prefix + binding) for prefix in ("", "always_", "release_", "repeatable_")):
            continue
        stock = defaults.find(section, binding)
        if not stock:
            continue
        value = stock[1].group("value")
        if any(chord(alt) in used for alt in value.split(b"|")):
            continue
        ini.insert_in_section(section, binding, value.decode())
        ini.insert_in_section(section, key, command)
        changes.append(f"[command] {binding} = {value.decode()} -> {command}")
    return ini.data(), changes


def atomic_write_bytes(path: Path, data: bytes) -> None:
    """Atomically replace the symlink-resolved target of `path`, keeping its mode."""
    path.parent.mkdir(parents=True, exist_ok=True)
    target = Path(os.path.realpath(path))
    try:
        mode = target.stat().st_mode & 0o7777
    except FileNotFoundError:
        mode = 0o644
    fd, tmp_name = tempfile.mkstemp(prefix=f".{target.name}.", suffix=".tmp", dir=str(target.parent))
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp_name, mode)
        os.replace(tmp_name, target)
    except BaseException:
        try:
            os.unlink(tmp_name)
        except FileNotFoundError:
            pass
        raise


def _gtk_stub_css(gtk_ver: str) -> bytes:
    return (
        f"/* Kanso OS — User {gtk_ver.upper()} overrides.\n"
        f" * Kanso's live-reloading Acrylic overlay is imported by the active Kanso-{{a,b}}{{,-dark}}\n"
        f" * GTK theme (~/.local/share/themes/) from ~/.config/kanso/{gtk_ver}.css so running GTK apps\n"
        f" * (such as Thunar and Firefox) pick up Dark/Light mode and accent color changes live\n"
        f" * without restarting. Do not @import ../kanso/tokens.css here (GTK loads user gtk.css once\n"
        f" * at startup and never reloads it).\n"
        f" */\n"
    ).encode("utf-8")


def _ensure_kanso_theme_wrappers(themes_root: Path, dry_run: bool, changes: list[str]) -> None:
    for slot in ("a", "b"):
        for variant in ("dark", "light"):
            name = f"Kanso-{slot}-dark" if variant == "dark" else f"Kanso-{slot}"
            tdir = themes_root / name
            index_path = tdir / "index.theme"
            index_bytes = (
                "[Desktop Entry]\n"
                "Type=X-GNOME-Metatheme\n"
                f"Name={name}\n"
                f"Comment=Kanso OS Live-Reloading Acrylic GTK Theme ({variant}, slot {slot})\n"
                "Encoding=UTF-8\n\n"
                "[X-GNOME-Metatheme]\n"
                f"GtkTheme={name}\n"
                f"IconTheme={'Kanso-Dark' if variant == 'dark' else 'Kanso-Light'}\n"
                "CursorTheme=phinger-cursors-dark\n"
            ).encode("utf-8")
            if not index_path.is_file() or index_path.read_bytes() != index_bytes:
                changes.append(f"install {index_path}")
                if not dry_run:
                    atomic_write_bytes(index_path, index_bytes)
            for gtk_ver in ("gtk-3.0", "gtk-4.0"):
                gdir = tdir / gtk_ver
                dark_bytes = (
                    f'@import url("file:///usr/share/themes/adw-gtk3-dark/{gtk_ver}/gtk.css");\n'
                    '@import url("file:///etc/skel/.config/kanso/tokens-dark.css");\n'
                    '@import url("../../../../../.config/kanso/tokens-dark.css");\n'
                    f'@import url("../../../../../.config/kanso/{gtk_ver}.css");\n'
                    '@import url("../../../../../.config/kanso/geometry.css");\n'
                ).encode("utf-8")
                light_bytes = (
                    f'@import url("file:///usr/share/themes/adw-gtk3/{gtk_ver}/gtk.css");\n'
                    '@import url("file:///etc/skel/.config/kanso/tokens-light.css");\n'
                    '@import url("../../../../../.config/kanso/tokens-light.css");\n'
                    f'@import url("../../../../../.config/kanso/{gtk_ver}.css");\n'
                    '@import url("../../../../../.config/kanso/geometry.css");\n'
                ).encode("utf-8")
                gtk_bytes = dark_bytes if variant == "dark" else light_bytes
                for fname, payload in (("gtk.css", gtk_bytes), ("gtk-dark.css", dark_bytes)):
                    fpath = gdir / fname
                    if not fpath.is_file() or fpath.read_bytes() != payload:
                        changes.append(f"install {fpath}")
                        if not dry_run:
                            atomic_write_bytes(fpath, payload)


def _migrate_gtk_settings_ini(data: bytes) -> tuple[bytes, list[str]]:
    ini = _IniLines(data)
    changes: list[str] = []
    theme = ini.find("Settings", "gtk-theme-name")
    if theme is not None:
        idx, match = theme
        val = match.group("value").decode("utf-8", "replace").strip()
        if val == "adw-gtk3-dark":
            ini.set_value(idx, match, "Kanso-a-dark")
            changes.append("[Settings] gtk-theme-name: adw-gtk3-dark -> Kanso-a-dark")
        elif val == "adw-gtk3":
            ini.set_value(idx, match, "Kanso-a")
            changes.append("[Settings] gtk-theme-name: adw-gtk3 -> Kanso-a")
    prefer_dark = ini.find("Settings", "gtk-application-prefer-dark-theme")
    if prefer_dark is not None:
        idx, match = prefer_dark
        val = match.group("value").decode("utf-8", "replace").strip().lower()
        if val in ("1", "true"):
            ini.set_value(idx, match, "0")
            changes.append("[Settings] gtk-application-prefer-dark-theme: 1 -> 0")
    return ini.data(), changes


def run_gtk_live_theme_migration(
    config_home: Path,
    home_dir: Path,
    state_dir: Path,
    dry_run: bool,
    quiet: bool,
    skel_config_dir: Path = Path("/etc/skel/.config"),
) -> int:
    marker = state_dir / f"{MIGRATION_GTK_LIVE_THEME}.done"
    if marker.exists():
        return 0
    if not (config_home / "gtk-3.0").is_dir() and not (config_home / "kanso").is_dir():
        return 0

    changes: list[str] = []

    for gtk_ver in ("gtk-3.0", "gtk-4.0"):
        user_css = config_home / gtk_ver / "gtk.css"
        kanso_overlay = config_home / "kanso" / f"{gtk_ver}.css"
        skel_overlay = skel_config_dir / "kanso" / f"{gtk_ver}.css"

        if user_css.is_file():
            raw = user_css.read_text(encoding="utf-8", errors="replace")
            if '@import url("../kanso/tokens.css");' in raw:
                if not kanso_overlay.is_file():
                    if skel_overlay.is_file():
                        overlay_bytes = skel_overlay.read_bytes()
                    else:
                        migrated = raw.replace('@import url("../kanso/tokens.css");\n', "")
                        migrated = migrated.replace('@import url("../kanso/typography.css");', '@import url("typography.css");')
                        migrated = migrated.replace('@import url("../kanso/extruded.css");', '@import url("extruded.css");')
                        overlay_bytes = migrated.encode("utf-8")
                    changes.append(f"create {kanso_overlay}")
                    if not dry_run:
                        atomic_write_bytes(kanso_overlay, overlay_bytes)
                changes.append(f"replace legacy {user_css} with live-theme stub")
                if not dry_run:
                    atomic_write_bytes(user_css, _gtk_stub_css(gtk_ver))
        elif not kanso_overlay.is_file() and skel_overlay.is_file():
            changes.append(f"seed {kanso_overlay}")
            if not dry_run:
                atomic_write_bytes(kanso_overlay, skel_overlay.read_bytes())

        ini_path = config_home / gtk_ver / "settings.ini"
        if ini_path.is_file():
            raw_ini = ini_path.read_bytes()
            new_ini, ini_changes = _migrate_gtk_settings_ini(raw_ini)
            for c in ini_changes:
                changes.append(f"{ini_path}: {c}")
            if not dry_run and new_ini != raw_ini:
                atomic_write_bytes(ini_path, new_ini)

    geom_user = config_home / "kanso" / "geometry.css"
    geom_skel = skel_config_dir / "kanso" / "geometry.css"
    if not geom_user.is_file() and geom_skel.is_file():
        changes.append(f"seed {geom_user}")
        if not dry_run:
            atomic_write_bytes(geom_user, geom_skel.read_bytes())

    themes_root = home_dir / ".local" / "share" / "themes"
    _ensure_kanso_theme_wrappers(themes_root, dry_run, changes)

    if not dry_run and home_dir.resolve() == Path.home().resolve() and shutil.which("gsettings"):
        proc = subprocess.run(
            ["gsettings", "get", "org.gnome.desktop.interface", "gtk-theme"],
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode == 0:
            cur = proc.stdout.strip().strip("'\"")
            if cur == "adw-gtk3-dark":
                subprocess.run(
                    ["gsettings", "set", "org.gnome.desktop.interface", "gtk-theme", "Kanso-a-dark"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    check=False,
                )
            elif cur == "adw-gtk3":
                subprocess.run(
                    ["gsettings", "set", "org.gnome.desktop.interface", "gtk-theme", "Kanso-a"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    check=False,
                )

    if dry_run:
        for change in changes:
            print(f"[DRY-RUN] {change}")
        return 0

    if not quiet:
        for change in changes:
            print(f"kanso-migrate-user-config: {change}")
    state_dir.mkdir(parents=True, exist_ok=True)
    marker.write_text("1\n", encoding="utf-8")
    return 0


def _default_wayfire_ini() -> Path:
    config_home = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(config_home) / "wayfire.ini"


def _default_state_dir() -> Path:
    state_home = os.environ.get("XDG_STATE_HOME") or str(Path.home() / ".local" / "state")
    return Path(state_home) / "kanso" / "migrations"


_SFWBAR_HOVER_SHADOW_RE = re.compile(
    r"(box-shadow:\s*inset\s+(?:0\s+-?2px\s+0|-?2px\s+0\s+0)\s+)alpha\(@kanso_fg_muted,\s*0\.35\);"
)
_SFWBAR_ACTIVE_SHADOW_RE = re.compile(
    r"(box-shadow:\s*inset\s+(?:0\s+-?2px\s+0|-?2px\s+0\s+0)\s+)@kanso_fg_muted;"
)

_SFWBAR_EXACT_REPLACEMENTS: tuple[tuple[str, str], ...] = (
    ("background-color: alpha(@kanso_hover, 0.38);", "background-color: @kanso_subtle_hover;"),
    ("border-color: alpha(@kanso_border, 0.38);", "border-color: @kanso_subtle_border;"),
    (
        "background-image: linear-gradient(@kanso_fg_muted, @kanso_fg_muted);",
        "background-image: linear-gradient(@kanso_bar_indicator, @kanso_bar_indicator);",
    ),
    ("color: alpha(@kanso_fg, 0.88);", "color: @kanso_fg;"),
    (
        "button#taskbar_preview_close:hover {\n  background-color: rgba(225, 29, 72, 0.94);\n  color: #ffffff;\n}",
        "button#taskbar_preview_close:hover {\n  background-color: @kanso_close_hover;\n  color: @kanso_close_fg;\n}",
    ),
    (
        "button#taskbar_preview_close:active {\n  background-color: rgba(190, 18, 60, 0.96);\n  color: #ffffff;\n}",
        "button#taskbar_preview_close:active {\n  background-color: @kanso_close_pressed;\n  color: @kanso_close_fg;\n}",
    ),
    ("background-color: alpha(@kanso_accent, 0.24);", "background-color: @kanso_active;"),
    ("border-top: 1px solid alpha(@kanso_border, 0.60);", "border-top: 1px solid @kanso_subtle_border;"),
    ("border-left: 1px solid alpha(@kanso_border, 0.60);", "border-left: 1px solid @kanso_subtle_border;"),
    (
        "background-image: linear-gradient(alpha(@kanso_fg_muted, 0.75), alpha(@kanso_fg_muted, 0.75));",
        "background-image: linear-gradient(@kanso_bar_indicator, @kanso_bar_indicator);",
    ),
)


def migrate_sfwbar_config_css(data: bytes) -> tuple[bytes, list[str]]:
    """Surgically migrate legacy alpha-stacking theme declarations inside sfwbar.config #CSS."""
    text = data.decode("utf-8", "replace")
    marker = re.search(r"(?m)^#CSS[ \t]*\r?$", text)
    if not marker:
        return data, []
    head = text[: marker.end()]
    css = text[marker.end() :]
    updated = css
    for old, new in _SFWBAR_EXACT_REPLACEMENTS:
        updated = updated.replace(old, new)
    updated = _SFWBAR_HOVER_SHADOW_RE.sub(r"\1@kanso_border_hi;", updated)
    updated = _SFWBAR_ACTIVE_SHADOW_RE.sub(r"\1@kanso_bar_indicator;", updated)
    if updated == css:
        return data, []
    return (head + updated).encode("utf-8"), ["migrate legacy #CSS alpha declarations to semantic tokens"]


_GTK_SURGICAL_REPLACEMENTS: tuple[tuple[str, str], ...] = (
    ("color: alpha(@kanso_fg, 0.90);", "color: @kanso_fg;"),
    ("background-color: alpha(currentColor, 0.14);", "background-color: @kanso_hover;"),
    ("background-color: alpha(currentColor, 0.22);", "background-color: @kanso_pressed;"),
    (
        "background-color: rgba(225, 29, 72, 0.94);\n    color: #ffffff;",
        "background-color: @kanso_close_hover;\n    color: @kanso_close_fg;",
    ),
    (
        "background-color: rgba(190, 18, 60, 0.96);\n    color: #ffffff;",
        "background-color: @kanso_close_pressed;\n    color: @kanso_close_fg;",
    ),
    ("background-color: alpha(@kanso_border_hi, 0.58);", "background-color: @kanso_tab_selected;"),
    ("background-color: alpha(@kanso_border_hi, 0.42);", "background-color: @kanso_tab_selected_inactive;"),
    ("color: alpha(@kanso_fg, 0.80);", "color: @kanso_fg_muted;"),
    ("color: alpha(@kanso_fg_muted, 0.72);", "color: @kanso_fg_muted;"),
    ("color: alpha(@kanso_fg, 0.78);", "color: @kanso_fg;"),
    ("background-color: alpha(@kanso_fg, 0.14);", "background-color: @kanso_hover;"),
    ("background-color: alpha(@kanso_fg, 0.22);", "background-color: @kanso_pressed;"),
    ("box-shadow: 0 2px 8px rgba(0, 0, 0, 0.28);", "box-shadow: 0 2px 8px @kanso_shadow;"),
    ("background-color: alpha(@kanso_fg, 0.16);", "background-color: @kanso_pressed;"),
    ("color: alpha(@kanso_fg_muted, 0.35);", "color: @kanso_fg_disabled;"),
    ("background-color: alpha(@kanso_bg, 0.35);", "background-color: @kanso_bg_recessed;"),
    ("background-color: alpha(@kanso_accent, 0.20);", "background-color: @kanso_thunar_hover_bg;"),
    ("background-color: alpha(@kanso_accent, 0.12);", "background-color: @kanso_thunar_hover_bg_backdrop;"),
    ("background-color: alpha(@kanso_accent, 0.18);", "background-color: @kanso_thunar_hover_bg;"),
    ("background-color: alpha(@kanso_accent, 0.10);", "background-color: @kanso_thunar_hover_bg_backdrop;"),
    ("background-color: alpha(@kanso_accent, 0.22);", "background-color: @kanso_thunar_selected_bg;"),
    ("background-color: alpha(@kanso_accent, 0.25);", "background-color: @kanso_thunar_selected_hover_bg;"),
    ("background-image: image(alpha(@kanso_accent, 0.22));", "background-image: image(@kanso_thunar_selected_bg);"),
    ("background-image: image(alpha(@kanso_accent, 0.25));", "background-image: image(@kanso_thunar_selected_hover_bg);"),
    ("background-color: alpha(@kanso_accent, 0.14);", "background-color: @kanso_thunar_selected_bg_backdrop;"),
)

_LEGACY_THUNAR_DEFINE_RE = re.compile(
    r"(?m)^@define-color\s+kanso_thunar_(?:selected_bg|selected_hover_bg|selected_bg_backdrop|hover_bg|hover_bg_backdrop|highlight_alpha|highlight_alpha_backdrop)\b[^\n]*\r?\n?"
)


def migrate_gtk_overlay_css(data: bytes, gtk_ver: str, skel_path: Path | None = None) -> tuple[bytes, list[str]]:
    """Upgrade unmodified Kanso gtk-{3.0,4.0}.css from skel, or surgically migrate custom copies."""
    digest = hashlib.sha256(data).hexdigest()
    expected_old = OLD_GTK3_CSS_SHA256 if gtk_ver == "gtk-3.0" else OLD_GTK4_CSS_SHA256
    if digest == expected_old and skel_path is not None and skel_path.is_file():
        skel_bytes = skel_path.read_bytes()
        if skel_bytes != data:
            return skel_bytes, [f"replace unmodified pre-v2 {gtk_ver}.css from skel"]

    text = data.decode("utf-8", "replace")
    updated = _LEGACY_THUNAR_DEFINE_RE.sub("", text)
    for old, new in _GTK_SURGICAL_REPLACEMENTS:
        updated = updated.replace(old, new)
    if updated == text:
        return data, []
    return updated.encode("utf-8"), [f"surgically migrate legacy alpha declarations in {gtk_ver}.css"]


def migrate_kvantum_light_kvconfig(data: bytes) -> tuple[bytes, list[str]]:
    """Value-guarded upgrade of pre-v2 KansoAcrylicLight.kvconfig defaults."""
    ini = _IniLines(data)
    changes: list[str] = []
    upgrades = (
        ("%General", "reduce_window_opacity", "50", "18"),
        ("%General", "reduce_menu_opacity", "50", "8"),
        ("GeneralColors", "disabled.text.color", "#8a8a8a", "#6e6e6e"),
    )
    for section, key, old_val, new_val in upgrades:
        found = ini.find(section, key)
        if found is None:
            continue
        idx, match = found
        cur = match.group("value").decode("utf-8", "replace").strip().lower()
        if cur == old_val.lower():
            ini.set_value(idx, match, new_val)
            changes.append(f"[{section}] {key}: {old_val} -> {new_val}")
    return ini.data(), changes


def migrate_foot_light_ini(data: bytes) -> tuple[bytes, list[str]]:
    """Value-guarded upgrade of pre-v2 foot/theme-light.ini alpha default (0.50 -> 0.82)."""
    ini = _IniLines(data)
    found = ini.find("colors-light", "alpha")
    if found is None:
        return data, []
    idx, match = found
    cur = match.group("value").decode("utf-8", "replace").strip()
    if cur in ("0.50", "0.5"):
        ini.set_value(idx, match, "0.82")
        return ini.data(), ["[colors-light] alpha: 0.50 -> 0.82"]
    return data, []


_TOKENS_LIGHT_V1_UPGRADES: dict[str, tuple[tuple[str, ...], str]] = {
    "kanso_bg": (("rgba(246, 246, 246, 0.50)",), "rgba(246, 246, 246, 0.82)"),
    "kanso_bg_elevated": (("rgba(236, 236, 236, 0.35)",), "rgba(255, 255, 255, 0.55)"),
    "kanso_bg_popover": (("rgba(250, 250, 250, 0.50)",), "rgba(250, 250, 250, 0.92)"),
    "kanso_bg_bar": (("rgba(246, 246, 246, 0.50)",), "rgba(246, 246, 246, 0.88)"),
    "kanso_border": (("rgba(0, 0, 0, 0.11)",), "rgba(0, 0, 0, 0.16)"),
    "kanso_border_hi": (("rgba(255, 255, 255, 0.65)", "rgba(0, 0, 0, 0.18)"), "rgba(0, 0, 0, 0.26)"),
    "kanso_shell_outline": (("rgba(0, 0, 0, 0.11)",), "rgba(0, 0, 0, 0.20)"),
    "kanso_top_bevel": (("rgba(255, 255, 255, 0.15)",), "rgba(255, 255, 255, 0.78)"),
    "kanso_top_bevel_inactive": (
        ("rgba(255, 255, 255, 0.08)", "rgba(255, 255, 255, 0.07)"),
        "rgba(255, 255, 255, 0.42)",
    ),
    "kanso_hover": (("rgba(0, 0, 0, 0.06)",), "rgba(0, 0, 0, 0.08)"),
    "kanso_fg_muted": (("#5c5c5c",), "#484848"),
    "kanso_urgent": (("#dc2626", "#b91c1c"), "#991b1b"),
}

_DEFINE_COLOR_LINE_RE = re.compile(
    r"^(?P<prefix>@define-color[ \t]+(?P<name>[A-Za-z0-9_]+)[ \t]+)(?P<val>[^;\r\n]+)(?P<suffix>;[ \t]*)$"
)


def migrate_tokens_light_v1_defaults(data: bytes) -> tuple[bytes, list[str]]:
    """Value-guarded upgrade of unmodified v1 Light token defaults in tokens-light.css."""
    lines = data.splitlines(keepends=True)
    changes: list[str] = []
    out: list[bytes] = []
    for raw in lines:
        body, eol = _split_eol(raw)
        decoded = body.decode("utf-8", "replace")
        m = _DEFINE_COLOR_LINE_RE.match(decoded)
        if m:
            name = m.group("name")
            val = m.group("val").strip()
            spec = _TOKENS_LIGHT_V1_UPGRADES.get(name)
            if spec and any(val.lower() == old.lower() for old in spec[0]):
                new_val = spec[1]
                out.append((m.group("prefix") + new_val + m.group("suffix")).encode("utf-8") + eol)
                changes.append(f"{name}: {val} -> {new_val}")
                continue
        out.append(raw)
    return b"".join(out), changes


def run_dual_mode_material_v2_migration(
    config_home: Path,
    home_dir: Path,
    state_dir: Path,
    dry_run: bool,
    quiet: bool,
    skel_config_dir: Path = Path("/etc/skel/.config"),
    kvantum_share_dir: Path = Path("/usr/share/Kvantum"),
) -> int:
    marker = state_dir / f"{MIGRATION_DUAL_MODE_V2}.done"
    if marker.exists():
        return 0
    themes_root = home_dir / ".local" / "share" / "themes"
    has_any_target = any(
        (config_home / sub).exists() for sub in ("kanso", "sfwbar", "Kvantum", "foot")
    ) or (themes_root / "Kanso-a").exists()
    if not has_any_target:
        return 0

    changes: list[str] = []

    # 1. Upgrade GTK A/B theme wrappers to two-layer (/etc/skel + user) token loading.
    if (config_home / "kanso").is_dir() or (themes_root / "Kanso-a").exists():
        _ensure_kanso_theme_wrappers(themes_root, dry_run, changes)

    # 2. Upgrade managed ~/.config/kanso/gtk-{3.0,4.0}.css cleanly.
    for gtk_ver in ("gtk-3.0", "gtk-4.0"):
        user_overlay = config_home / "kanso" / f"{gtk_ver}.css"
        if user_overlay.is_file():
            raw = user_overlay.read_bytes()
            new_bytes, overlay_changes = migrate_gtk_overlay_css(
                raw, gtk_ver, skel_config_dir / "kanso" / f"{gtk_ver}.css"
            )
            for c in overlay_changes:
                changes.append(f"{user_overlay}: {c}")
            if not dry_run and new_bytes != raw:
                atomic_write_bytes(user_overlay, new_bytes)

    # 3. Surgically migrate legacy #CSS declarations inside ~/.config/sfwbar/sfwbar.config.
    sfwbar_cfg = config_home / "sfwbar" / "sfwbar.config"
    if sfwbar_cfg.is_file():
        raw = sfwbar_cfg.read_bytes()
        new_bytes, sfw_changes = migrate_sfwbar_config_css(raw)
        for c in sfw_changes:
            changes.append(f"{sfwbar_cfg}: {c}")
        if not dry_run and new_bytes != raw:
            atomic_write_bytes(sfwbar_cfg, new_bytes)

    # 4. Update unmodified user ~/.config/Kvantum/KansoAcrylicLight/{kvconfig,svg}.
    user_kv_dir = config_home / "Kvantum" / "KansoAcrylicLight"
    user_kv_svg = user_kv_dir / "KansoAcrylicLight.svg"
    share_kv_svg = kvantum_share_dir / "KansoAcrylicLight" / "KansoAcrylicLight.svg"
    if user_kv_svg.exists() and not user_kv_svg.is_symlink() and user_kv_svg.is_file():
        svg_bytes = user_kv_svg.read_bytes()
        if hashlib.sha256(svg_bytes).hexdigest() == OLD_KVANTUM_LIGHT_SVG_SHA256 and share_kv_svg.is_file():
            new_svg = share_kv_svg.read_bytes()
            if new_svg != svg_bytes:
                changes.append(f"{user_kv_svg}: replace unmodified pre-v2 Light tooltip SVG")
                if not dry_run:
                    atomic_write_bytes(user_kv_svg, new_svg)

    user_kv_cfg = user_kv_dir / "KansoAcrylicLight.kvconfig"
    if user_kv_cfg.is_file():
        raw = user_kv_cfg.read_bytes()
        new_bytes, kv_changes = migrate_kvantum_light_kvconfig(raw)
        for c in kv_changes:
            changes.append(f"{user_kv_cfg}: {c}")
        if not dry_run and new_bytes != raw:
            atomic_write_bytes(user_kv_cfg, new_bytes)

    # 5. Value-guarded Light Foot opacity upgrade (0.50 -> 0.82).
    foot_light = config_home / "foot" / "theme-light.ini"
    if foot_light.is_file():
        raw = foot_light.read_bytes()
        new_bytes, foot_changes = migrate_foot_light_ini(raw)
        for c in foot_changes:
            changes.append(f"{foot_light}: {c}")
        if not dry_run and new_bytes != raw:
            atomic_write_bytes(foot_light, new_bytes)

    # 6. Value-guarded Light v1 default token upgrades in ~/.config/kanso/tokens-light.css.
    tokens_light = config_home / "kanso" / "tokens-light.css"
    if tokens_light.is_file():
        raw = tokens_light.read_bytes()
        new_bytes, tok_changes = migrate_tokens_light_v1_defaults(raw)
        for c in tok_changes:
            changes.append(f"{tokens_light}: {c}")
        if not dry_run and new_bytes != raw:
            atomic_write_bytes(tokens_light, new_bytes)

    if dry_run:
        for change in changes:
            print(f"[DRY-RUN] {change}")
        return 0

    if not quiet:
        for change in changes:
            print(f"kanso-migrate-user-config: {change}")
    state_dir.mkdir(parents=True, exist_ok=True)
    marker.write_text("1\n", encoding="utf-8")
    return 0


def run_command_menu_migration(
    config_home: Path, state_dir: Path, dry_run: bool, quiet: bool,
    skel_config_dir: Path = Path("/etc/skel/.config"),
) -> None:
    """Update only the previous stock menu sections, keeping user rules and radii."""
    marker = state_dir / "snug-command-menus.done"
    if marker.exists() or not (config_home / "kanso").is_dir():
        return

    for name, start, end, previous in (
        ("gtk-3.0.css", b"/* Global Kanso GTK3 context menus", b" menuitem arrow,",
         "eadb26ac38fb1b84fb00d05c5071457a8942ac556dec3f352d64870c52fb798b"),
        ("gtk-4.0.css", b"popover > contents {", b"/* Global Kanso minimal static",
         "9716e270dfb22c032b3459288d893c324d84bc7c5545a27ab04a222eb1656b33"),
    ):
        user = config_home / "kanso" / name
        source = skel_config_dir / "kanso" / name
        if not user.is_file() or not source.is_file():
            continue
        data = user.read_bytes()
        stock = source.read_bytes()
        old = data.find(start)
        new = stock.find(b"/* Snug (C)" if name == "gtk-3.0.css" else start)
        if min(old, new) < 0 or end not in data[old:] or end not in stock[new:]:
            continue
        stop = data.index(end, old)
        if hashlib.sha256(data[old:stop]).hexdigest() != previous:
            continue
        if dry_run or not quiet:
            print(f"Update command menu styles in {user}")
        if not dry_run:
            atomic_write_bytes(user, data[:old] + stock[new:stock.index(end, new)] + data[stop:])

    # The generated file may use any of the user's window corner settings.
    path = config_home / "kanso/geometry.css"
    if path.is_file():
        data = path.read_bytes()
        header = re.match(rb"/\* Generated by kanso-settings .*?shell_radius=(\d+)px", data)
        if header and b"popover.menu modelbutton," not in data:
            radius = int(header[1])
            selector = b"menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded) menuitem"
            rows = b",\n".join([selector, b"." + selector, b".context-" + selector])
            old = re.escape(rows) + rb" \{\n( *)border-radius: " + str(max(0, radius - 2)).encode() + rb"px;"
            new = b"popover.menu modelbutton,\n" + rows + b" {\n" + rb"\1border-radius: " + str(max(0, radius - 4)).encode() + b"px;"
            updated = re.sub(old, new, data, count=1)
            if updated != data:
                if dry_run or not quiet:
                    print(f"Update command menu corners in {path}")
                if not dry_run:
                    atomic_write_bytes(path, updated)

    if not dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        marker.write_text("1\n", encoding="utf-8")


def run_floating_menu_migration(
    config_home: Path, state_dir: Path, dry_run: bool, quiet: bool,
    skel_config_dir: Path = Path("/etc/skel/.config"),
) -> None:
    """Upgrade stock menu rules without regenerating user layouts or palettes."""
    marker = state_dir / "floating-command-menus.done"
    theme = config_home / "kanso"
    stock = skel_config_dir / "kanso"
    if marker.exists() or not theme.is_dir() or not (stock / "extruded.css").is_file():
        return

    def save(path: Path, data: bytes) -> None:
        if path.read_bytes() == data:
            return
        if dry_run or not quiet:
            print(f"Update floating command menus in {path}")
        if not dry_run:
            atomic_write_bytes(path, data)

    # Replace only unmodified sections. In particular, retain any CSS appended
    # after the stock rules and preserve per-profile radii in geometry.css.
    for name, start, new, end, digest in (
        ("gtk-3.0.css", b"/* Keep popup", b"/* Clear the toolkit frame", b"headerbar,\nheaderbar:backdrop",
         "2d7da96740d83638e584f72ecc5c1320787a5e1667ae3de841b1c531a48b4371"),
        ("gtk-3.0.css", b".csd popover.background,", b".csd popover.background,", b"/* Snug (C)",
         "7f2b5f808558e7da7e4abd3d79266b365d97d2d9740f7fcfc4ab86c0caca3e41"),
        ("gtk-4.0.css", b"popover.menu > contents {", b"popover.menu > contents {", b"/* adw-gtk3 adds",
         "e2d429546bd6e2331131054475264b6b1a0959b44f8ccfbf3d69bcc4ae7f7a74"),
    ):
        path = theme / name
        if not path.is_file() or not (stock / name).is_file():
            continue
        data, source = path.read_bytes(), (stock / name).read_bytes()
        a, b = data.find(start), source.find(new)
        if min(a, b) < 0 or end not in data[a:] or end not in source[b:]:
            continue
        stop = data.index(end, a)
        if hashlib.sha256(data[a:stop]).hexdigest() == digest:
            save(path, data[:a] + source[b:source.index(end, b)] + data[stop:])

    path = theme / "extruded.css"
    if path.is_file():
        data = path.read_bytes()
        start = b"/* Floating command menus."
        source = (stock / path.name).read_bytes()
        if start not in data and start in source:
            save(path, data.rstrip() + b"\n\n" + source[source.index(start):])

    path = theme / "geometry.css"
    if path.is_file() and (stock / path.name).is_file():
        data, source = path.read_bytes(), (stock / path.name).read_bytes()
        start, end = b"window.popup:not(.kanso-extruded-shell) decoration,", b"popover.background,\n.csd popover.background,"
        if data.startswith(b"/* Generated by kanso-settings") and start not in data and start in source:
            save(path, data.replace(end, source[source.index(start):source.index(end)] + end, 1))

    path = config_home / "sfwbar/sfwbar.config"
    if path.is_file():
        old = b"menu#taskbar_menu:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;"
        save(path, path.read_bytes().replace(old, old.replace(b"bg_popover", b"bg_menu"), 1))

    for mode, previous, current in (("Dark", 50, 30), ("Light", 8, 5)):
        path = theme / f"tokens-{mode.lower()}.css"
        if path.is_file() and (stock / path.name).is_file():
            data = path.read_bytes()
            role = b"@define-color kanso_bg_menu "
            if role not in data:
                for line in (stock / path.name).read_bytes().splitlines():
                    if line.startswith(role):
                        save(path, data.rstrip() + b"\n" + line + b"\n")
        name = f"KansoAcrylic{mode}"
        path = config_home / "Kvantum" / name / f"{name}.kvconfig"
        if path.is_file() and not path.is_symlink():
            ini = _IniLines(path.read_bytes())
            found = ini.find("%General", "reduce_menu_opacity")
            if found and found[1].group("value") == str(previous).encode():
                ini.set_value(*found, str(current))
                save(path, ini.data())

    if not dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        marker.write_text("1\n", encoding="utf-8")


def run_scrollbar_migration(
    config_home: Path, state_dir: Path, dry_run: bool, quiet: bool,
    kvantum_share_dir: Path = Path("/usr/share/Kvantum"),
) -> None:
    """Update stock Kanso scrollbars without replacing user colors or custom artwork."""
    marker = state_dir / "kvantum-scrollbars.done"
    if marker.exists():
        return

    old_artwork = {
        "Dark": "761bbcf8e870e0cfe5c066e318e18a9108e9c71a9bd68599b4e393d09b21d7b1",
        "Light": "5134f671016ed19d9748f72b56174668bf92aee49ae11bd6e6280523481c1a41",
    }
    previous = {"transient_scrollbar": b"true", "scroll_width": b"10", "scroll_min_extent": b"36"}
    for mode in ("Dark", "Light"):
        name = f"KansoAcrylic{mode}"
        user = config_home / "Kvantum" / name
        stock = kvantum_share_dir / name
        path = user / f"{name}.kvconfig"
        source = stock / path.name
        if not path.is_file() or path.is_symlink() or not source.is_file():
            continue
        raw = path.read_bytes()
        if b"[ScrollbarSlider]" in raw or b"[ScrollbarGroove]" in raw:
            continue
        ini = _IniLines(raw)
        if not all((pair := ini.find("%General", k)) and pair[1]["value"] == v for k, v in previous.items()):
            continue
        data, section, rest = source.read_bytes().partition(b"[ScrollbarSlider]")
        defaults = _IniLines(data)
        if not all(defaults.find("%General", key) for key in previous):
            continue
        for key in previous:
            ini.set_value(*ini.find("%General", key), defaults.find("%General", key)[1]["value"].decode())
        svg = user / f"{name}.svg"
        artwork = stock / svg.name
        if not section or not artwork.is_file():
            continue
        # Older profiles can have a copy instead of a link to the system artwork.
        if svg.is_file() and not svg.samefile(artwork):
            old = svg.read_bytes()
            new = artwork.read_bytes()
            if old != new:
                if svg.is_symlink() or hashlib.sha256(old).hexdigest() != old_artwork[mode]:
                    continue
                if not dry_run:
                    atomic_write_bytes(svg, new)
        elif not svg.is_file():
            continue
        if dry_run or not quiet:
            print(f"Update scrollbar geometry in {path}")
        if not dry_run:
            atomic_write_bytes(path, ini.data().rstrip() + b"\n\n" + section + rest)

    if not dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        marker.write_text("1\n", encoding="utf-8")


def run_thunar_selection_migration(
    config_home: Path, state_dir: Path, dry_run: bool, quiet: bool,
    skel_config_dir: Path = Path("/etc/skel/.config"),
) -> None:
    """Update only fills generated from this palette's accent and the old opacity."""
    marker = state_dir / "thunar-neutral-selection.done"
    if marker.exists():
        return

    roles = ("selected_bg", "selected_hover_bg", "selected_bg_backdrop", "hover_bg", "hover_bg_backdrop")
    for mode, alphas in (("dark", (22, 25, 14, 20, 12)), ("light", (14, 18, 10, 8, 5))):
        path = config_home / "kanso" / f"tokens-{mode}.css"
        stock = skel_config_dir / "kanso" / path.name
        if not path.is_file() or not stock.is_file():
            continue
        data = path.read_bytes()
        accent = re.search(rb"(?m)^@define-color +kanso_accent +#([0-9a-fA-F]{6});", data)
        if not accent:
            continue
        rgb = ", ".join(map(str, bytes.fromhex(accent[1].decode())))
        defaults = stock.read_bytes()
        updated = data
        for role, opacity in zip(roles, alphas):
            prefix = rb"(?m)^@define-color +kanso_thunar_" + role.encode() + rb" +"
            new = re.search(prefix + rb"[^;\n]+;", defaults)
            if new:
                old = f"rgba({rgb}, 0.{opacity:02});".encode()
                updated = re.sub(prefix + re.escape(old), new[0], updated)
        if updated != data:
            if dry_run or not quiet:
                print(f"Update Thunar selection colors in {path}")
            if not dry_run:
                atomic_write_bytes(path, updated)

    if not dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        marker.write_text("1\n", encoding="utf-8")


def run_file_chooser_migration(config_home: Path, state_dir: Path, dry_run: bool, quiet: bool) -> None:
    marker = state_dir / f"{MIGRATION_FILE_CHOOSER}.done"
    if marker.exists():
        return

    path = config_home / "xdg-desktop-portal" / "portals.conf"
    if path.is_file():
        ini = _IniLines(path.read_bytes())
        key = "org.freedesktop.impl.portal.FileChooser"
        found = ini.find("preferred", key)
        if found and found[1].group("value") == b"gtk":
            ini.set_value(*found, "kanso;gtk")
            if not dry_run:
                atomic_write_bytes(path, ini.data())
            if dry_run or not quiet:
                prefix = "[DRY-RUN]" if dry_run else "kanso-migrate-user-config:"
                print(f"{prefix} {path}: {key}: gtk -> kanso;gtk")

    # A user without a file inherits the system default and may opt out later.
    if not dry_run:
        state_dir.mkdir(parents=True, exist_ok=True)
        marker.write_text("1\n", encoding="utf-8")


_USER_DIR_LINE_RE = re.compile(r'^\s*XDG_TEMPLATES_DIR\s*=\s*"((?:\\.|[^"\\])*)"\s*$')


def _unescape_xdg_user_dir(raw: str) -> str:
    return re.sub(r"\\(.)", r"\1", raw)


def resolve_xdg_templates_dir(config_home: Path, home_dir: Path) -> Path:
    """Resolve XDG_TEMPLATES_DIR from user-dirs.dirs, matching Thunar's ~/Templates fallback."""
    fallback = home_dir / "Templates"
    user_dirs = config_home / "user-dirs.dirs"
    if not user_dirs.is_file():
        return fallback

    resolved: Path | None = None
    for raw_line in user_dirs.read_text(encoding="utf-8", errors="replace").splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        match = _USER_DIR_LINE_RE.match(raw_line)
        if not match:
            continue
        raw_val = match.group(1)
        if raw_val == "$HOME" or raw_val.startswith("$HOME/"):
            suffix = _unescape_xdg_user_dir(raw_val[len("$HOME") :]).lstrip("/")
            candidate = home_dir / suffix if suffix else home_dir
        else:
            unescaped = _unescape_xdg_user_dir(raw_val)
            if not unescaped.startswith("/"):
                continue
            candidate = Path(unescaped)
        resolved = candidate

    if resolved is None:
        return fallback
    try:
        if resolved.resolve() == home_dir.resolve():
            return fallback
    except OSError:
        if os.path.normpath(str(resolved)) == os.path.normpath(str(home_dir)):
            return fallback
    return resolved


def run_thunar_templates_migration(
    config_home: Path,
    home_dir: Path,
    state_dir: Path,
    dry_run: bool,
    quiet: bool,
    templates_source_dir: Path = DEFAULT_TEMPLATES_SHARE_DIR,
) -> int:
    """Seed default Thunar Create Document templates into XDG_TEMPLATES_DIR once per user."""
    marker = state_dir / f"{MIGRATION_THUNAR_TEMPLATES}.done"
    if marker.exists():
        return 0
    if not templates_source_dir.is_dir():
        return 0
    if not (config_home / "user-dirs.dirs").is_file() and not (home_dir / "Templates").is_dir():
        return 0

    source_files = sorted(
        p for p in templates_source_dir.iterdir() if p.is_file() and not p.name.startswith(".")
    )
    if not source_files:
        return 0

    templates_dir = resolve_xdg_templates_dir(config_home, home_dir)
    if templates_dir.exists() and not templates_dir.is_dir():
        return 0

    changes: list[str] = []
    for src_file in source_files:
        dest = templates_dir / src_file.name
        if dest.exists() or dest.is_symlink():
            continue
        changes.append(f"seed {dest}")
        if not dry_run:
            atomic_write_bytes(dest, src_file.read_bytes())

    if dry_run:
        for change in changes:
            print(f"[DRY-RUN] {change}")
        return 0

    if not quiet:
        for change in changes:
            print(f"kanso-migrate-user-config: {change}")
    state_dir.mkdir(parents=True, exist_ok=True)
    marker.write_text("1\n", encoding="utf-8")
    return 0


_THUNAR_SYM_SIDEPANE_TRUE_RE = re.compile(
    rb'(<property\s+name="misc-symbolic-icons-in-sidepane"\s+type="bool"\s+value=")true("\s*/>)'
)


def run_thunar_colored_sidepane_migration(
    config_home: Path,
    home_dir: Path,
    state_dir: Path,
    dry_run: bool,
    quiet: bool,
) -> int:
    """Switch unmodified Thunar misc-symbolic-icons-in-sidepane=true to false once."""
    marker = state_dir / f"{MIGRATION_THUNAR_COLOR_SIDEPANE}.done"
    if marker.exists():
        return 0

    thunar_xml = config_home / "xfce4" / "xfconf" / "xfce-perchannel-xml" / "thunar.xml"
    if not thunar_xml.is_file():
        return 0

    raw = thunar_xml.read_bytes()
    updated, count = _THUNAR_SYM_SIDEPANE_TRUE_RE.subn(rb"\g<1>false\g<2>", raw, count=1)

    if dry_run:
        if count:
            print(f"[DRY-RUN] {thunar_xml}: misc-symbolic-icons-in-sidepane: true -> false")
        return 0

    if count:
        atomic_write_bytes(thunar_xml, updated)
        if not quiet:
            print(f"kanso-migrate-user-config: {thunar_xml}: misc-symbolic-icons-in-sidepane: true -> false")
        if home_dir.resolve() == Path.home().resolve() and shutil.which("xfconf-query"):
            proc = subprocess.run(
                ["xfconf-query", "-c", "thunar", "-p", "/misc-symbolic-icons-in-sidepane"],
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode == 0 and proc.stdout.strip().lower() == "true":
                subprocess.run(
                    ["xfconf-query", "-c", "thunar", "-p", "/misc-symbolic-icons-in-sidepane", "-s", "false"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    check=False,
                )

    state_dir.mkdir(parents=True, exist_ok=True)
    marker.write_text("1\n", encoding="utf-8")
    return 0


def run(wayfire_ini: Path, state_dir: Path, dry_run: bool, quiet: bool) -> int:
    marker = state_dir / f"{MIGRATION_ALTF4}.done"
    if not marker.exists() and wayfire_ini.is_file():
        data = wayfire_ini.read_bytes()
        new_data, changes = migrate_wayfire_altf4(data)
        if dry_run:
            for change in changes:
                print(f"[DRY-RUN] {wayfire_ini}: {change}")
        else:
            if new_data != data:
                atomic_write_bytes(wayfire_ini, new_data)
                if not quiet:
                    for change in changes:
                        print(f"kanso-migrate-user-config: {wayfire_ini}: {change}")
            state_dir.mkdir(parents=True, exist_ok=True)
            marker.write_text("1\n", encoding="utf-8")

    config_home = wayfire_ini.parent
    home_dir = config_home.parent

    blur_opaque_marker = state_dir / f"{MIGRATION_BLUR_OPAQUE}.done"
    if not blur_opaque_marker.exists() and wayfire_ini.is_file():
        theme_state_path = config_home / "kanso" / "theme-state"
        theme_mode = "dark"
        if theme_state_path.is_file():
            raw_mode = theme_state_path.read_text(encoding="utf-8", errors="replace").strip().lower()
            if raw_mode in ("dark", "light"):
                theme_mode = raw_mode
        data = wayfire_ini.read_bytes()
        new_data, changes = migrate_wayfire_blur_opaque_views(data, theme_mode=theme_mode)
        if dry_run:
            for change in changes:
                print(f"[DRY-RUN] {wayfire_ini}: {change}")
        else:
            if new_data != data:
                atomic_write_bytes(wayfire_ini, new_data)
                if not quiet:
                    for change in changes:
                        print(f"kanso-migrate-user-config: {wayfire_ini}: {change}")
            state_dir.mkdir(parents=True, exist_ok=True)
            blur_opaque_marker.write_text("1\n", encoding="utf-8")

    run_gtk_live_theme_migration(config_home, home_dir, state_dir, dry_run, quiet)
    run_dual_mode_material_v2_migration(config_home, home_dir, state_dir, dry_run, quiet)
    run_command_menu_migration(config_home, state_dir, dry_run, quiet)
    run_floating_menu_migration(config_home, state_dir, dry_run, quiet)
    run_scrollbar_migration(config_home, state_dir, dry_run, quiet)
    run_thunar_selection_migration(config_home, state_dir, dry_run, quiet)
    run_file_chooser_migration(config_home, state_dir, dry_run, quiet)
    run_thunar_templates_migration(config_home, home_dir, state_dir, dry_run, quiet)
    run_thunar_colored_sidepane_migration(config_home, home_dir, state_dir, dry_run, quiet)

    for name, migrate in ((MIGRATION_MEDIA_KEYS, migrate_wayfire_media_keys),
                          (MIGRATION_REMOVE_LAUNCH, remove_wayfire_launch_feedback),
                          (MIGRATION_FLYOUTS, migrate_wayfire_flyouts),
                          (MIGRATION_MEDIA_OVERLAY, migrate_media_overlay),
                          ("wayfire-media-shade", migrate_media_shade),
                          ("wayfire-media-recording", migrate_media_recording)):
        marker = state_dir / f"{name}.done"
        if marker.exists() or not wayfire_ini.is_file():
            continue
        data = wayfire_ini.read_bytes()
        new_data, changes = migrate(data)
        if dry_run:
            for change in changes:
                print(f"[DRY-RUN] {wayfire_ini}: {change}")
        else:
            if new_data != data:
                atomic_write_bytes(wayfire_ini, new_data)
                if not quiet:
                    for change in changes:
                        print(f"kanso-migrate-user-config: {wayfire_ini}: {change}")
            state_dir.mkdir(parents=True, exist_ok=True)
            marker.write_text("1\n", encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--wayfire-ini", type=Path, default=None, help="wayfire.ini path (default: XDG_CONFIG_HOME)")
    parser.add_argument("--state-dir", type=Path, default=None, help="migration marker dir (default: XDG_STATE_HOME)")
    parser.add_argument("--dry-run", action="store_true", help="print planned changes without writing")
    parser.add_argument("--quiet", action="store_true", help="suppress change messages")
    args = parser.parse_args(argv)

    wayfire_ini = args.wayfire_ini or _default_wayfire_ini()
    state_dir = args.state_dir or _default_state_dir()
    try:
        return run(wayfire_ini, state_dir, args.dry_run, args.quiet)
    except OSError as exc:
        print(f"kanso-migrate-user-config: skipped ({exc})", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
