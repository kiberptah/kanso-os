#!/usr/bin/env python3
"""Sync curated Microsoft Fluent UI System Icons SVGs listed in configs/icons/fluent-manifest.tsv."""

from __future__ import annotations

import concurrent.futures
import sys
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
ICONS_DIR = REPO_ROOT / "configs" / "icons"
MANIFEST_PATH = ICONS_DIR / "fluent-manifest.tsv"
SVG_DIR = ICONS_DIR / "fluent-svg"
LICENSE_PATH = ICONS_DIR / "LICENSE.fluent-ui-system-icons"

UPSTREAM_REPO = "microsoft/fluentui-system-icons"
UPSTREAM_COMMIT = "a3de63245b4fa49c30e20d9838593a105affe774"


def fetch_raw(rel_path: str) -> bytes:
    quoted = urllib.parse.quote(rel_path, safe="/")
    url = f"https://raw.githubusercontent.com/{UPSTREAM_REPO}/{UPSTREAM_COMMIT}/{quoted}"
    req = urllib.request.Request(url, headers={"User-Agent": "kanso-os-sync-fluent-icons"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return resp.read()


def main() -> int:
    SVG_DIR.mkdir(parents=True, exist_ok=True)

    wanted: dict[str, str] = {}
    for lineno, raw in enumerate(MANIFEST_PATH.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 4:
            print(f"[FAIL] {MANIFEST_PATH}:{lineno}: expected 4 tab-separated columns", file=sys.stderr)
            return 1
        _, _, svg_file, upstream_path = parts
        if svg_file in wanted and wanted[svg_file] != upstream_path:
            print(
                f"[FAIL] Conflicting upstream paths for {svg_file}: {wanted[svg_file]} vs {upstream_path}",
                file=sys.stderr,
            )
            return 1
        wanted[svg_file] = upstream_path

    # Fetch MIT license
    lic_bytes = fetch_raw("LICENSE")
    LICENSE_PATH.write_bytes(lic_bytes.replace(b"\r\n", b"\n"))

    # Fetch SVGs in parallel
    def download_one(item: tuple[str, str]) -> tuple[str, str]:
        svg_file, upstream_path = item
        try:
            data = fetch_raw(upstream_path).replace(b"\r\n", b"\n")
        except Exception as exc:
            raise RuntimeError(f"Failed to fetch {svg_file} ({upstream_path}): {exc}") from exc
        text = data.decode("utf-8")
        if not text.endswith("\n"):
            text += "\n"
        # Validate XML before writing
        ET.fromstring(text)
        (SVG_DIR / svg_file).write_text(text, encoding="utf-8")
        return svg_file, upstream_path

    with concurrent.futures.ThreadPoolExecutor(max_workers=12) as pool:
        results = list(pool.map(download_one, sorted(wanted.items())))

    # Remove stale SVGs no longer referenced in manifest
    removed = 0
    for existing in sorted(SVG_DIR.glob("*.svg")):
        if existing.name not in wanted:
            existing.unlink()
            removed += 1

    print(
        f"[PASS] Synced {len(results)} Fluent UI SVG(s) from {UPSTREAM_REPO}@{UPSTREAM_COMMIT[:12]} "
        f"(removed {removed} stale file(s))."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
