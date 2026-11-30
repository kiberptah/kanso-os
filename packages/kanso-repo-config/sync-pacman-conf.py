#!/usr/bin/env python3
"""Idempotently align /etc/pacman.conf with Kanso OS staged-snapshot & [kanso] repo priority."""

from __future__ import annotations

import re
import sys
from pathlib import Path

KANSO_INCLUDE = "Include = /etc/pacman.d/kanso-repo.conf"
KANSO_MIRRORLIST = "Include = /etc/pacman.d/kanso-mirrorlist"


def sync_pacman_conf(path: Path) -> bool:
    if not path.is_file():
        return False

    original = path.read_text(encoding="utf-8")
    text = original

    # 1. Enable Color and ParallelDownloads = 5 under [options]
    text = re.sub(r"(?m)^#Color\s*$", "Color", text)
    text = re.sub(r"(?m)^#ParallelDownloads\s*=\s*\d+\s*$", "ParallelDownloads = 5", text)

    # 2. Uncomment [multilib] block if commented out
    text = re.sub(
        r"(?m)^#\[multilib\]\n#Include = /etc/pacman\.d/mirrorlist\s*$",
        f"[multilib]\n{KANSO_MIRRORLIST}",
        text,
    )

    # 3. Point [core], [extra], and [multilib] at /etc/pacman.d/kanso-mirrorlist
    lines = text.splitlines()
    out: list[str] = []
    section = ""
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            section = stripped[1:-1]
            out.append(line)
            continue
        if section in {"core", "extra", "multilib"} and stripped == "Include = /etc/pacman.d/mirrorlist":
            out.append(KANSO_MIRRORLIST)
        else:
            out.append(line)
    text = "\n".join(out) + ("\n" if original.endswith("\n") else "")

    # 4. Ensure Include = /etc/pacman.d/kanso-repo.conf appears ABOVE [extra]
    if KANSO_INCLUDE not in text:
        extra_match = re.search(r"(?m)^\[extra\]\s*$", text)
        if extra_match:
            idx = extra_match.start()
            text = text[:idx] + f"{KANSO_INCLUDE}\n\n" + text[idx:]
        else:
            text = text.rstrip("\n") + f"\n\n{KANSO_INCLUDE}\n"

    if text != original:
        path.write_text(text, encoding="utf-8")
        return True
    return False


def main() -> int:
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("/etc/pacman.conf")
    sync_pacman_conf(target)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
