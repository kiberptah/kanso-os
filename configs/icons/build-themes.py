#!/usr/bin/env python3
"""Materialize Kanso OS system icon wrapper themes from configs/icons/theme.toml.

Reads configs/icons/theme.toml (the single source of truth for wrapper theme names,
backing icon pack inheritance, and optional symbolic alias symlinks) and emits the
Dark and Light Freedesktop icon themes (`Kanso-Dark` and `Kanso-Light`).

Each wrapper theme provides ONLY:
  1. `index.theme` inheriting the backing pack configured in `theme.toml`
     (currently `Papirus-Dark,hicolor` / `Papirus-Light,hicolor`).
  2. Optional symbolic alias symlinks from `aliases_file` pointing into the backing
     pack's native monochrome symbolic SVGs (bridging any Freedesktop `*-symbolic`
     names not present verbatim in the upstream icon pack).
  3. Curated Papirus-compliant programmatic app icon overrides from `custom_app_icons.py`
     (currently `system-file-manager` / `org.xfce.thunar` across sizes 16..64 + `@2x`).
"""

from __future__ import annotations

import os
import shutil
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

from custom_app_icons import (
    APP_ICON_SIZES,
    FILE_MANAGER_ALIASES,
    render_file_manager_svg,
)
from papirus_folders import (
    CHAINED_FOLDER_ALIASES,
    FOLDER_ICON_SIZES,
    PRIMARY_GREY_FOLDERS,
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


@dataclass(frozen=True)
class ModeSpec:
    key: str
    name: str
    inherits: tuple[str, ...]
    comment: str


@dataclass(frozen=True)
class ThemeManifest:
    package: str
    symbolic_source_dir: str
    aliases_file: str
    example: str
    follows_color_scheme: bool
    modes: tuple[ModeSpec, ...]


def load_manifest(manifest_path: Path) -> ThemeManifest:
    data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    meta = data.get("meta")
    modes_raw = data.get("modes")
    if not isinstance(meta, dict) or not isinstance(modes_raw, dict):
        raise ValueError(f"{manifest_path}: expected [meta] and [modes.<mode>] tables")

    package = str(meta.get("package", "")).strip()
    symbolic_source_dir = str(meta.get("symbolic_source_dir", "")).strip()
    aliases_file = str(meta.get("aliases_file", "")).strip()
    example = str(meta.get("example", "view-app-grid-symbolic")).strip()
    follows_color_scheme = bool(meta.get("follows_color_scheme", True))

    if not package:
        raise ValueError(f"{manifest_path}: [meta].package must be non-empty")
    if not symbolic_source_dir or "/" in symbolic_source_dir or ".." in symbolic_source_dir:
        raise ValueError(f"{manifest_path}: invalid [meta].symbolic_source_dir '{symbolic_source_dir}'")

    modes: list[ModeSpec] = []
    for key in ("dark", "light"):
        entry = modes_raw.get(key)
        if not isinstance(entry, dict):
            raise ValueError(f"{manifest_path}: missing [modes.{key}] table")
        name = str(entry.get("name", "")).strip()
        inherits_raw = entry.get("inherits")
        comment = str(entry.get("comment", "")).strip()
        if not name or "/" in name or ".." in name:
            raise ValueError(f"{manifest_path}: invalid [modes.{key}].name '{name}'")
        if not isinstance(inherits_raw, list) or not inherits_raw or not all(
            isinstance(x, str) and x.strip() for x in inherits_raw
        ):
            raise ValueError(f"{manifest_path}: [modes.{key}].inherits must be a non-empty list of strings")
        modes.append(
            ModeSpec(
                key=key,
                name=name,
                inherits=tuple(x.strip() for x in inherits_raw),
                comment=comment or f"Kanso OS {key} icon theme wrapper",
            )
        )

    return ThemeManifest(
        package=package,
        symbolic_source_dir=symbolic_source_dir,
        aliases_file=aliases_file,
        example=example,
        follows_color_scheme=follows_color_scheme,
        modes=tuple(modes),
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
        category, icon_name, target_rel = parts
        if category not in CATEGORY_META:
            raise ValueError(f"{aliases_path}:{lineno}: unsupported category '{category}'")
        if not target_rel.endswith(".svg") or target_rel.startswith("/") or ".." in Path(target_rel).parts:
            raise ValueError(f"{aliases_path}:{lineno}: invalid symbolic target '{target_rel}'")
        key = (category, icon_name)
        if key in seen:
            raise ValueError(f"{aliases_path}:{lineno}: duplicate entry ({category}, {icon_name})")
        seen.add(key)
        entries.append((category, icon_name, target_rel))
    return entries


# Papirus colored device icons shadowed by monochrome panel/ icons at 22/24px.
# Symlinking them into Kanso-{Dark,Light}'s <size>x<size>/devices ensures file managers
# (e.g. Thunar "File System" and mounted disks) render full-color Papirus drives while
# leaving *-symbolic and tray network-* icons untouched.
COLOR_DEVICE_SIZES: tuple[int, ...] = (22, 24)
COLOR_DEVICE_OVERRIDES: tuple[str, ...] = ("drive-harddisk",)


def _app_icon_dirs() -> list[str]:
    dirs: list[str] = []
    for sz in APP_ICON_SIZES:
        dirs.append(f"{sz}x{sz}/apps")
        dirs.append(f"{sz}x{sz}@2x/apps")
    return dirs


def _device_icon_dirs() -> list[str]:
    dirs: list[str] = []
    for sz in COLOR_DEVICE_SIZES:
        dirs.append(f"{sz}x{sz}/devices")
        dirs.append(f"{sz}x{sz}@2x/devices")
    return dirs


def _place_icon_dirs() -> list[str]:
    dirs: list[str] = []
    for sz in FOLDER_ICON_SIZES:
        dirs.append(f"{sz}x{sz}/places")
        dirs.append(f"{sz}x{sz}@2x/places")
    return dirs


def render_index_theme(manifest: ThemeManifest, mode: ModeSpec, categories: list[str]) -> str:
    app_dirs = _app_icon_dirs()
    device_dirs = _device_icon_dirs()
    place_dirs = _place_icon_dirs()
    dirs = ",".join([*categories, *app_dirs, *device_dirs, *place_dirs])
    lines = [
        "[Icon Theme]",
        f"Name={mode.name}",
        f"Comment={mode.comment}",
        f"Inherits={','.join(mode.inherits)}",
        f"Example={manifest.example}",
        f"FollowsColorScheme={'true' if manifest.follows_color_scheme else 'false'}",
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
    for sz in COLOR_DEVICE_SIZES:
        for suffix, scale in (("", None), ("@2x", 2)):
            stanza = [
                f"[{sz}x{sz}{suffix}/devices]",
                "Context=Devices",
                f"Size={sz}",
            ]
            if scale is not None:
                stanza.append(f"Scale={scale}")
            stanza.extend(["Type=Fixed", ""])
            lines.extend(stanza)
    for sz in FOLDER_ICON_SIZES:
        is_bottom = sz == FOLDER_ICON_SIZES[0]
        is_top = sz == FOLDER_ICON_SIZES[-1]
        for suffix, scale in (("", None), ("@2x", 2)):
            stanza = [
                f"[{sz}x{sz}{suffix}/places]",
                "Context=Places",
                f"Size={sz}",
            ]
            if scale is not None:
                stanza.append(f"Scale={scale}")
            if is_bottom:
                stanza.extend(["MinSize=16", f"MaxSize={sz}", "Type=Scalable"])
            elif is_top:
                stanza.extend([f"MinSize={sz}", "MaxSize=512", "Type=Scalable"])
            else:
                stanza.append("Type=Fixed")
            stanza.append("")
            lines.extend(stanza)
    return "\n".join(lines)


def build_themes(src_icons_dir: Path, dest_icons_root: Path) -> None:
    manifest = load_manifest(src_icons_dir / "theme.toml")
    entries: list[tuple[str, str, str]] = []
    if manifest.aliases_file:
        entries = parse_aliases(src_icons_dir / manifest.aliases_file)

    used_categories: list[str] = []
    for cat, _, _ in entries:
        if cat not in used_categories:
            used_categories.append(cat)

    # Preserve canonical order defined in CATEGORY_META
    ordered_cats = [c for c in CATEGORY_META if c in used_categories]

    # Pre-render curated Papirus-style app icon overrides once for both modes
    fm_svgs: dict[int, str] = {sz: render_file_manager_svg(sz) for sz in APP_ICON_SIZES}

    for mode in manifest.modes:
        theme_root = dest_icons_root / mode.name
        if theme_root.exists():
            shutil.rmtree(theme_root)
        theme_root.mkdir(parents=True, exist_ok=True)
        (theme_root / "index.theme").write_text(
            render_index_theme(manifest, mode, ordered_cats),
            encoding="utf-8",
        )

        # Materialize symbolic alias symlinks pointing into /usr/share/icons/<symbolic_source_dir>/
        for cat, icon_name, target_rel in entries:
            cat_dir = theme_root / cat
            cat_dir.mkdir(parents=True, exist_ok=True)
            out_path = cat_dir / f"{icon_name}.svg"
            depth = len(Path(cat).parts) + 1  # +1 for wrapper theme dir (e.g. Kanso-Dark)
            rel_prefix = "/".join([".."] * depth)
            os.symlink(f"{rel_prefix}/{manifest.symbolic_source_dir}/{target_rel}", out_path)

        # Materialize pixel-aligned Papirus-style custom app icons (and @2x directory symlinks)
        for sz in APP_ICON_SIZES:
            size_dir = f"{sz}x{sz}"
            apps_dir = theme_root / size_dir / "apps"
            apps_dir.mkdir(parents=True, exist_ok=True)
            canonical = apps_dir / "system-file-manager.svg"
            canonical.write_text(fm_svgs[sz], encoding="utf-8")
            for alias in FILE_MANAGER_ALIASES:
                os.symlink("system-file-manager.svg", apps_dir / f"{alias}.svg")
            if sz in COLOR_DEVICE_SIZES:
                dev_dir = theme_root / size_dir / "devices"
                dev_dir.mkdir(parents=True, exist_ok=True)
                for dev_icon in COLOR_DEVICE_OVERRIDES:
                    os.symlink(
                        f"../../../{manifest.symbolic_source_dir}/{size_dir}/devices/{dev_icon}.svg",
                        dev_dir / f"{dev_icon}.svg",
                    )
            if sz in FOLDER_ICON_SIZES:
                places_dir = theme_root / size_dir / "places"
                places_dir.mkdir(parents=True, exist_ok=True)
                for name, grey_target in PRIMARY_GREY_FOLDERS:
                    os.symlink(
                        f"../../../{manifest.symbolic_source_dir}/{size_dir}/places/{grey_target}",
                        places_dir / name,
                    )
                for alias_name, local_target in CHAINED_FOLDER_ALIASES:
                    os.symlink(local_target, places_dir / alias_name)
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
