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

A completed migration is recorded under $XDG_STATE_HOME/kanso/migrations/ so a
user who later reverts a value on purpose is never migrated again.
"""

from __future__ import annotations

import argparse
import os
import re
import sys
import tempfile
from pathlib import Path

MIGRATION_ALTF4 = "wayfire-altf4-close"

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

    def data(self) -> bytes:
        return b"".join(self.lines)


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
    target = Path(os.path.realpath(path))
    mode = target.stat().st_mode & 0o7777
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


def _default_wayfire_ini() -> Path:
    config_home = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(config_home) / "wayfire.ini"


def _default_state_dir() -> Path:
    state_home = os.environ.get("XDG_STATE_HOME") or str(Path.home() / ".local" / "state")
    return Path(state_home) / "kanso" / "migrations"


def run(wayfire_ini: Path, state_dir: Path, dry_run: bool, quiet: bool) -> int:
    marker = state_dir / f"{MIGRATION_ALTF4}.done"
    if marker.exists():
        return 0
    if not wayfire_ini.is_file():
        # No user config yet (Wayfire defaults / future skel copy already carry the new
        # bindings); leave the marker unset so a later login can still migrate.
        return 0

    data = wayfire_ini.read_bytes()
    new_data, changes = migrate_wayfire_altf4(data)
    if dry_run:
        for change in changes:
            print(f"[DRY-RUN] {wayfire_ini}: {change}")
        return 0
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
