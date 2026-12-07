#!/usr/bin/env python3
"""Kanso OS — Sync StartupNotify=true desktop-entry activation overlays.

GLib's GDesktopAppInfo (gio/gdesktopappinfo.c) only forwards Wayland
XDG_ACTIVATION_TOKEN / D-Bus activation-token when the target .desktop file
declares StartupNotify=true in [Desktop Entry]. Many modern Wayland apps
(Telegram, Discord, Obsidian, qBittorrent, mpv, etc.) omit StartupNotify or set
it to false due to legacy X11 busy-cursor semantics.

This helper closes that gap for native GIO callers (Firefox, Thunar, gio launch)
without forking [core] glib2 or injecting LD_PRELOAD:
  1. System & Flatpak .desktop files are mirrored (only when needed) into
     $XDG_STATE_HOME/kanso/desktop-activation/applications/ with
     StartupNotify=true, which is prepended ahead of Flatpak exports in
     XDG_DATA_DIRS (and below $XDG_DATA_HOME/applications). Stale or no-longer-
     needed overlays are pruned automatically.
  2. Regular user .desktop files in $XDG_DATA_HOME/applications (such as
     self-rewriting standalone binaries like Telegram/TSupport) are patched
     in-place ONLY when StartupNotify is absent (explicit StartupNotify=false
     and X-Kanso-Keep-StartupNotify=true are always respected).
"""

from __future__ import annotations

import argparse
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

KEEP_OPT_OUT_KEY = "X-Kanso-Keep-StartupNotify"


@dataclass(frozen=True)
class DesktopEntryAnalysis:
    entry_start: int
    entry_end: int
    startup_notify_line: int | None
    app_type: str | None
    hidden: bool
    terminal: bool
    has_mime_or_dbus: bool
    startup_notify: str | None
    keep_opt_out: bool


@dataclass
class SyncReport:
    overlay_written: list[str]
    overlay_removed: list[str]
    user_patched: list[str]

    @property
    def changed(self) -> bool:
        return bool(self.overlay_written or self.overlay_removed or self.user_patched)


def analyze_desktop_entry(lines: list[str]) -> DesktopEntryAnalysis | None:
    """Parse the [Desktop Entry] section without losing formatting or other sections."""
    entry_start: int | None = None
    entry_end = len(lines)

    for idx, raw in enumerate(lines):
        stripped = raw.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            if entry_start is None:
                if stripped == "[Desktop Entry]":
                    entry_start = idx
            else:
                entry_end = idx
                break

    if entry_start is None:
        return None

    app_type: str | None = None
    hidden = False
    terminal = False
    has_mime = False
    dbus_activatable = False
    startup_notify: str | None = None
    startup_notify_line: int | None = None
    keep_opt_out = False

    for idx in range(entry_start + 1, entry_end):
        stripped = lines[idx].strip()
        if not stripped or stripped.startswith("#") or "=" not in stripped:
            continue
        key, val = stripped.split("=", 1)
        key = key.strip()
        val = val.strip()
        if key == "Type":
            app_type = val
        elif key == "Hidden":
            hidden = val.lower() == "true"
        elif key == "Terminal":
            terminal = val.lower() == "true"
        elif key == "MimeType":
            has_mime = bool(val)
        elif key == "DBusActivatable":
            dbus_activatable = val.lower() == "true"
        elif key == "StartupNotify":
            startup_notify = val.lower()
            startup_notify_line = idx
        elif key == KEEP_OPT_OUT_KEY:
            keep_opt_out = val.lower() == "true"

    return DesktopEntryAnalysis(
        entry_start=entry_start,
        entry_end=entry_end,
        startup_notify_line=startup_notify_line,
        app_type=app_type,
        hidden=hidden,
        terminal=terminal,
        has_mime_or_dbus=has_mime or dbus_activatable,
        startup_notify=startup_notify,
        keep_opt_out=keep_opt_out,
    )


def needs_overlay(analysis: DesktopEntryAnalysis) -> bool:
    """Return True if a system/Flatpak .desktop entry needs a StartupNotify=true overlay."""
    return (
        analysis.app_type == "Application"
        and not analysis.hidden
        and not analysis.terminal
        and analysis.has_mime_or_dbus
        and not analysis.keep_opt_out
        and analysis.startup_notify != "true"
    )


def needs_user_inplace_patch(analysis: DesktopEntryAnalysis) -> bool:
    """Return True if a user ~/.local/share/applications entry is missing StartupNotify."""
    return (
        analysis.app_type == "Application"
        and not analysis.hidden
        and not analysis.terminal
        and analysis.has_mime_or_dbus
        and not analysis.keep_opt_out
        and analysis.startup_notify is None
    )


def apply_startup_notify_true(content: str, analysis: DesktopEntryAnalysis) -> str:
    """Insert or replace StartupNotify=true cleanly inside [Desktop Entry]."""
    normalized = content.replace("\r\n", "\n").replace("\r", "\n")
    lines = normalized.splitlines()

    if analysis.startup_notify_line is not None:
        lines[analysis.startup_notify_line] = "StartupNotify=true"
    else:
        insert_at = analysis.entry_end
        while insert_at > analysis.entry_start + 1 and not lines[insert_at - 1].strip():
            insert_at -= 1
        lines.insert(insert_at, "StartupNotify=true")

    return "\n".join(lines) + "\n"


def atomic_write_text(target: Path, content: str, mode: int | None = None) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{target.name}.", dir=str(target.parent))
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
        if mode is not None:
            os.chmod(tmp_path, stat.S_IMODE(mode))
        else:
            os.chmod(tmp_path, 0o644)
        os.replace(tmp_path, target)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


def default_overlay_apps_dir() -> Path:
    state_home = os.environ.get("XDG_STATE_HOME")
    base = Path(state_home) if state_home else Path.home() / ".local" / "state"
    return base / "kanso" / "desktop-activation" / "applications"


def default_user_apps_dir() -> Path:
    data_home = os.environ.get("XDG_DATA_HOME")
    base = Path(data_home) if data_home else Path.home() / ".local" / "share"
    return base / "applications"


def default_source_dirs() -> list[Path]:
    data_home = os.environ.get("XDG_DATA_HOME")
    user_data = Path(data_home) if data_home else Path.home() / ".local" / "share"
    return [
        user_data / "flatpak" / "exports" / "share" / "applications",
        Path("/var/lib/flatpak/exports/share/applications"),
        Path("/usr/local/share/applications"),
        Path("/usr/share/applications"),
    ]


def refresh_desktop_db(apps_dir: Path) -> None:
    tool = shutil.which("update-desktop-database")
    if tool is None or not apps_dir.is_dir():
        return
    subprocess.run([tool, "-q", str(apps_dir)], check=False)


def sync_desktop_activation(
    *,
    source_dirs: list[Path],
    overlay_apps_dir: Path,
    user_apps_dir: Path | None,
    dry_run: bool = False,
) -> SyncReport:
    report = SyncReport(overlay_written=[], overlay_removed=[], user_patched=[])
    seen_ids: set[str] = set()
    desired_overlays: dict[str, str] = {}

    for src_dir in source_dirs:
        if not src_dir.is_dir():
            continue
        for entry in sorted(src_dir.glob("*.desktop")):
            if entry.name in seen_ids or not entry.is_file():
                continue
            seen_ids.add(entry.name)
            try:
                raw = entry.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue

            analysis = analyze_desktop_entry(raw.replace("\r\n", "\n").splitlines())
            if analysis is None or not needs_overlay(analysis):
                continue
            desired_overlays[entry.name] = apply_startup_notify_true(raw, analysis)

    overlay_changed = False
    if not dry_run:
        overlay_apps_dir.mkdir(parents=True, exist_ok=True)

    for name, desired_text in sorted(desired_overlays.items()):
        target = overlay_apps_dir / name
        existing_text: str | None = None
        if target.is_file():
            try:
                existing_text = target.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                existing_text = None
        if existing_text != desired_text:
            report.overlay_written.append(name)
            overlay_changed = True
            if not dry_run:
                atomic_write_text(target, desired_text)

    if overlay_apps_dir.is_dir():
        for existing in sorted(overlay_apps_dir.glob("*.desktop")):
            if existing.name not in desired_overlays:
                report.overlay_removed.append(existing.name)
                overlay_changed = True
                if not dry_run:
                    existing.unlink(missing_ok=True)

    if overlay_changed and not dry_run:
        refresh_desktop_db(overlay_apps_dir)

    user_changed = False
    if user_apps_dir is not None and user_apps_dir.is_dir():
        for entry in sorted(user_apps_dir.glob("*.desktop")):
            if entry.is_symlink() or not entry.is_file():
                continue
            try:
                st = entry.stat()
                if not os.access(entry, os.W_OK):
                    continue
                raw = entry.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue

            analysis = analyze_desktop_entry(raw.replace("\r\n", "\n").splitlines())
            if analysis is None or not needs_user_inplace_patch(analysis):
                continue

            updated = apply_startup_notify_true(raw, analysis)
            if updated != raw:
                report.user_patched.append(entry.name)
                user_changed = True
                if not dry_run:
                    atomic_write_text(entry, updated, mode=st.st_mode)

    if user_changed and not dry_run and user_apps_dir is not None:
        refresh_desktop_db(user_apps_dir)

    return report


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Sync Kanso OS StartupNotify=true desktop-entry activation overlays"
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Check whether overlays/user entries are in sync (exit 1 if changes are needed)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Show planned changes without modifying any files",
    )
    parser.add_argument("--quiet", action="store_true", help="Suppress routine status output")
    parser.add_argument(
        "--overlay-dir",
        type=Path,
        default=None,
        help="Override overlay applications directory",
    )
    parser.add_argument(
        "--user-apps-dir",
        type=Path,
        default=None,
        help="Override user ~/.local/share/applications directory",
    )
    parser.add_argument(
        "--no-user-inplace",
        action="store_true",
        help="Skip patching missing StartupNotify keys in ~/.local/share/applications",
    )
    parser.add_argument(
        "--source-dir",
        action="append",
        type=Path,
        default=None,
        help="Override source applications directories (repeatable, priority order)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    dry_run = args.dry_run or args.check
    overlay_dir = args.overlay_dir or default_overlay_apps_dir()
    source_dirs = args.source_dir if args.source_dir is not None else default_source_dirs()
    user_dir = None if args.no_user_inplace else (args.user_apps_dir or default_user_apps_dir())

    report = sync_desktop_activation(
        source_dirs=source_dirs,
        overlay_apps_dir=overlay_dir,
        user_apps_dir=user_dir,
        dry_run=dry_run,
    )

    if not args.quiet:
        prefix = "[DRY-RUN] " if dry_run else ""
        if report.changed:
            print(
                f"{prefix}desktop-activation sync: "
                f"{len(report.overlay_written)} overlay(s) written, "
                f"{len(report.overlay_removed)} pruned, "
                f"{len(report.user_patched)} user entry(s) patched"
            )
            for name in report.overlay_written:
                print(f"  + overlay: {name}")
            for name in report.overlay_removed:
                print(f"  - overlay: {name}")
            for name in report.user_patched:
                print(f"  ~ user:    {name}")
        else:
            print(f"{prefix}desktop-activation sync: up to date")

    if args.check and report.changed:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
