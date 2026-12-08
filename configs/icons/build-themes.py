#!/usr/bin/env python3
"""Materialize Kanso-Papirus-Dark and Kanso-Papirus-Light Freedesktop icon themes.

Emits two lightweight overlay icon themes that inherit papirus-icon-theme directly
for all monochrome symbolic icons, panel/tray icons, actions, and colorful app/folder/mimetype
icons:
  - Kanso-Papirus-Dark  (inherits Papirus-Dark,hicolor)
  - Kanso-Papirus-Light (inherits Papirus-Light,hicolor)

The overlay provides ONLY:
  1. Symbolic alias symlinks listed in configs/icons/papirus-aliases.tsv pointing
     into Papirus's native monochrome symbolic SVGs (bridging the few Freedesktop
     *-symbolic names not present verbatim in stock papirus-icon-theme).
  2. Curated Papirus-compliant programmatic app icon overrides from custom_app_icons.py
     (currently system-file-manager / org.xfce.thunar across sizes 16..64 + @2x).
"""

from __future__ import annotations

import os
import shutil
import sys
from pathlib import Path

from custom_app_icons import (
    APP_ICON_SIZES,
    FILE_MANAGER_ALIASES,
    render_file_manager_svg,
)

CATEGORY_META: dict[str, tuple[str, int]] = {
    "symbolic/actions": ("Actions", 16),
    "symbolic/apps": ("Applications", 16),
    "symbolic/categories": ("Categories", 16),
    "symbolic/devices": ("Devices", 16),
    "symbolic/emblems": ("Emblems", 16),
    "symbolic/places": ("Places", 16),
    "symbolic/status": ("Status", 16),
    "symbolic/ui": ("UI", 16),
}

MODES: tuple[tuple[str, str], ...] = (
    ("Dark", "Papirus-Dark"),
    ("Light", "Papirus-Light"),
)


def parse_aliases(aliases_path: Path) -> list[tuple[str, str, str]]:
    entries: list[tuple[str, str, str]] = []
    seen: set[tuple[str, str]] = set()
    for lineno, raw in enumerate(aliases_path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 3:
            raise ValueError(f"{aliases_path}:{lineno}: expected 3 tab-separated columns, got {len(parts)}")
        category, icon_name, papirus_rel = parts
        if category not in CATEGORY_META:
            raise ValueError(f"{aliases_path}:{lineno}: unsupported category '{category}'")
        if not papirus_rel.endswith(".svg") or papirus_rel.startswith("/") or ".." in Path(papirus_rel).parts:
            raise ValueError(f"{aliases_path}:{lineno}: invalid Papirus target '{papirus_rel}'")
        key = (category, icon_name)
        if key in seen:
            raise ValueError(f"{aliases_path}:{lineno}: duplicate entry ({category}, {icon_name})")
        seen.add(key)
        entries.append((category, icon_name, papirus_rel))
    return entries


def _app_icon_dirs() -> list[str]:
    dirs: list[str] = []
    for sz in APP_ICON_SIZES:
        dirs.append(f"{sz}x{sz}/apps")
        dirs.append(f"{sz}x{sz}@2x/apps")
    return dirs


def render_index_theme(mode: str, inherits_base: str, categories: list[str]) -> str:
    app_dirs = _app_icon_dirs()
    dirs = ",".join([*categories, *app_dirs])
    lines = [
        "[Icon Theme]",
        f"Name=Kanso-Papirus-{mode}",
        f"Comment=Kanso OS Papirus monochrome & curated Papirus-style app overlay ({mode}), inheriting {inherits_base}",
        f"Inherits={inherits_base},hicolor",
        "Example=view-app-grid-symbolic",
        "FollowsColorScheme=true",
        "",
        f"Directories={dirs}",
        "",
    ]
    for cat in categories:
        context, size = CATEGORY_META[cat]
        lines.extend(
            [
                f"[{cat}]",
                f"Context={context}",
                f"Size={size}",
                "MinSize=8",
                "MaxSize=256",
                "Type=Scalable",
                "",
            ]
        )
    for sz in APP_ICON_SIZES:
        is_top = sz == APP_ICON_SIZES[-1]
        for suffix, scale in (("", None), ("@2x", 2)):
            stanza = [
                f"[{sz}x{sz}{suffix}/apps]",
                "Context=Applications",
                f"Size={sz}",
            ]
            if scale is not None:
                stanza.append(f"Scale={scale}")
            if is_top:
                stanza.extend(["MinSize=64", "MaxSize=512", "Type=Scalable"])
            else:
                stanza.append("Type=Fixed")
            stanza.append("")
            lines.extend(stanza)
    return "\n".join(lines)


def build_themes(src_icons_dir: Path, dest_icons_root: Path) -> None:
    aliases_path = src_icons_dir / "papirus-aliases.tsv"
    entries = parse_aliases(aliases_path)

    used_categories: list[str] = []
    for cat, _, _ in entries:
        if cat not in used_categories:
            used_categories.append(cat)

    # Preserve canonical order defined in CATEGORY_META
    ordered_cats = [c for c in CATEGORY_META if c in used_categories]

    # Pre-render curated Papirus-style app icon overrides once for both modes
    fm_svgs: dict[int, str] = {sz: render_file_manager_svg(sz) for sz in APP_ICON_SIZES}

    for mode, inherits_base in MODES:
        theme_root = dest_icons_root / f"Kanso-Papirus-{mode}"
        if theme_root.exists():
            shutil.rmtree(theme_root)
        theme_root.mkdir(parents=True, exist_ok=True)
        (theme_root / "index.theme").write_text(
            render_index_theme(mode, inherits_base, ordered_cats),
            encoding="utf-8",
        )

        # Materialize symbolic alias symlinks pointing into /usr/share/icons/Papirus/
        for cat, icon_name, papirus_rel in entries:
            cat_dir = theme_root / cat
            cat_dir.mkdir(parents=True, exist_ok=True)
            out_path = cat_dir / f"{icon_name}.svg"
            depth = len(Path(cat).parts) + 1  # +1 for Kanso-Papirus-<Mode>
            rel_prefix = "/".join([".."] * depth)
            os.symlink(f"{rel_prefix}/Papirus/{papirus_rel}", out_path)

        # Materialize pixel-aligned Papirus-style custom app icons (and @2x directory symlinks)
        for sz in APP_ICON_SIZES:
            size_dir = f"{sz}x{sz}"
            apps_dir = theme_root / size_dir / "apps"
            apps_dir.mkdir(parents=True, exist_ok=True)
            canonical = apps_dir / "system-file-manager.svg"
            canonical.write_text(fm_svgs[sz], encoding="utf-8")
            for alias in FILE_MANAGER_ALIASES:
                os.symlink("system-file-manager.svg", apps_dir / f"{alias}.svg")
            os.symlink(size_dir, theme_root / f"{size_dir}@2x")


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(f"Usage: {argv[0]} <src_icons_dir> <dest_usr_share_icons>", file=sys.stderr)
        return 2
    src_icons_dir = Path(argv[1]).resolve()
    dest_icons_root = Path(argv[2]).resolve()
    build_themes(src_icons_dir, dest_icons_root)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
