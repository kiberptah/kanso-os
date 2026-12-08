#!/usr/bin/env python3
"""Materialize Kanso-Fluent-Dark and Kanso-Fluent-Light Freedesktop icon themes.

Reads configs/icons/fluent-manifest.tsv and configs/icons/fluent-svg/*.svg and emits
two lightweight monochrome UI overlay icon themes that inherit papirus-icon-theme:
  - Kanso-Fluent-Dark  (default fill #ececec, inherits Papirus-Dark,hicolor)
  - Kanso-Fluent-Light (default fill #212121, inherits Papirus-Light,hicolor)

GTK3/GTK4 automatically recolor all `*-symbolic.svg` entries to the active widget CSS
foreground color; emitting mode-tuned default fills also keeps non-symbolic tray icons
(`nm-applet`, `blueman-tray`), taskbar context menu icons, and Qt icons crisp in both
Dark and Light modes.
"""

from __future__ import annotations

import os
import re
import shutil
import sys
from pathlib import Path

from custom_app_icons import (
    APP_ICON_SIZES,
    FILE_MANAGER_ALIASES,
    render_file_manager_svg,
)

CATEGORY_META: dict[str, tuple[str, int]] = {
    "symbolic/actions": ("Actions", 20),
    "symbolic/apps": ("Applications", 20),
    "symbolic/categories": ("Categories", 20),
    "symbolic/devices": ("Devices", 20),
    "symbolic/emblems": ("Emblems", 20),
    "symbolic/places": ("Places", 20),
    "symbolic/status": ("Status", 20),
    "symbolic/ui": ("UI", 20),
    "panel/24": ("Panel", 24),
    "scalable/actions": ("Actions", 20),
}

MODES: tuple[tuple[str, str, str], ...] = (
    ("Dark", "#ececec", "Papirus-Dark"),
    ("Light", "#212121", "Papirus-Light"),
)

FILL_RE = re.compile(r'fill="(?:#212121|#242424|#000000|#000|black)"', re.IGNORECASE)


def parse_manifest(manifest_path: Path) -> list[tuple[str, str, str, str]]:
    entries: list[tuple[str, str, str, str]] = []
    seen: set[tuple[str, str]] = set()
    for lineno, raw in enumerate(manifest_path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 4:
            raise ValueError(f"{manifest_path}:{lineno}: expected 4 tab-separated columns, got {len(parts)}")
        category, icon_name, svg_file, upstream_path = parts
        if category not in CATEGORY_META:
            raise ValueError(f"{manifest_path}:{lineno}: unsupported category '{category}'")
        key = (category, icon_name)
        if key in seen:
            raise ValueError(f"{manifest_path}:{lineno}: duplicate entry ({category}, {icon_name})")
        seen.add(key)
        entries.append((category, icon_name, svg_file, upstream_path))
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
        f"Name=Kanso-Fluent-{mode}",
        f"Comment=Kanso OS Fluent UI monochrome symbolic & tray overlay + curated Papirus-style app overrides ({mode}), inheriting {inherits_base} (MIT)",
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


def recolor_svg(svg_text: str, fill_hex: str) -> str:
    return FILL_RE.sub(f'fill="{fill_hex}"', svg_text)


def build_themes(src_icons_dir: Path, dest_icons_root: Path) -> None:
    manifest_path = src_icons_dir / "fluent-manifest.tsv"
    svg_dir = src_icons_dir / "fluent-svg"
    entries = parse_manifest(manifest_path)

    svg_cache: dict[str, str] = {}
    used_categories: list[str] = []
    for cat, _, svg_file, _ in entries:
        if cat not in used_categories:
            used_categories.append(cat)
        if svg_file not in svg_cache:
            svg_path = svg_dir / svg_file
            if not svg_path.is_file():
                raise FileNotFoundError(f"Missing Fluent SVG asset: {svg_path}")
            svg_cache[svg_file] = svg_path.read_text(encoding="utf-8")

    # Preserve canonical order defined in CATEGORY_META
    ordered_cats = [c for c in CATEGORY_META if c in used_categories]

    # Pre-render curated Papirus-style app icon overrides once for both modes
    fm_svgs: dict[int, str] = {sz: render_file_manager_svg(sz) for sz in APP_ICON_SIZES}

    for mode, fill_hex, inherits_base in MODES:
        theme_root = dest_icons_root / f"Kanso-Fluent-{mode}"
        if theme_root.exists():
            shutil.rmtree(theme_root)
        theme_root.mkdir(parents=True, exist_ok=True)
        (theme_root / "index.theme").write_text(
            render_index_theme(mode, inherits_base, ordered_cats),
            encoding="utf-8",
        )

        # Materialize icons with per-category symlink deduplication for shared Fluent SVGs
        written_by_cat_svg: dict[tuple[str, str], str] = {}
        for cat, icon_name, svg_file, _ in entries:
            cat_dir = theme_root / cat
            cat_dir.mkdir(parents=True, exist_ok=True)
            out_path = cat_dir / f"{icon_name}.svg"
            dedup_key = (cat, svg_file)
            if dedup_key in written_by_cat_svg:
                os.symlink(written_by_cat_svg[dedup_key], out_path)
            else:
                out_path.write_text(recolor_svg(svg_cache[svg_file], fill_hex), encoding="utf-8")
                written_by_cat_svg[dedup_key] = f"{icon_name}.svg"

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
