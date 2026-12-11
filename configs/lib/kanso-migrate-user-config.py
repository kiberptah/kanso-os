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

A completed migration is recorded under $XDG_STATE_HOME/kanso/migrations/ so a
user who later reverts a value on purpose is never migrated again.
"""

from __future__ import annotations

import argparse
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
                    '@import url("../../../../../.config/kanso/tokens-dark.css");\n'
                    f'@import url("../../../../../.config/kanso/{gtk_ver}.css");\n'
                    '@import url("../../../../../.config/kanso/geometry.css");\n'
                ).encode("utf-8")
                light_bytes = (
                    f'@import url("file:///usr/share/themes/adw-gtk3/{gtk_ver}/gtk.css");\n'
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
