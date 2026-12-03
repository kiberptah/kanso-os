#!/usr/bin/env python3
"""Idempotently wire pam_oo7.so into /etc/pam.d/greetd and /etc/pam.d/passwd for Kanso OS."""

from __future__ import annotations

import argparse
import re
from pathlib import Path

GREETD_AUTH_LINE = "-auth      optional     pam_oo7.so"
GREETD_SESSION_LINE = "-session   optional     pam_oo7.so auto_start"
PASSWD_PASSWORD_LINE = "-password  optional     pam_oo7.so"


def _ensure_pam_entry(lines: list[str], stack: str, entry: str) -> tuple[list[str], bool]:
    existing_re = re.compile(rf"^\s*-?{stack}\s+.*\bpam_oo7\.so\b")
    if any(existing_re.match(line) for line in lines):
        return lines, False

    stack_re = re.compile(rf"^\s*-?{stack}\s+")
    last_idx: int | None = None
    for idx, line in enumerate(lines):
        if stack_re.match(line):
            last_idx = idx

    updated = list(lines)
    if last_idx is not None:
        updated.insert(last_idx + 1, entry)
    else:
        updated.append(entry)
    return updated, True


def _sync_pam_file(path: Path, rules: tuple[tuple[str, str], ...]) -> bool:
    if not path.is_file():
        return False

    original = path.read_text(encoding="utf-8")
    lines = original.splitlines()
    changed = False
    for stack, entry in rules:
        lines, entry_changed = _ensure_pam_entry(lines, stack, entry)
        changed = changed or entry_changed

    if not changed:
        return False

    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return True


def sync_oo7_pam(root: Path = Path("/")) -> bool:
    pam_dir = root / "etc" / "pam.d"
    changed_greetd = _sync_pam_file(
        pam_dir / "greetd",
        (
            ("auth", GREETD_AUTH_LINE),
            ("session", GREETD_SESSION_LINE),
        ),
    )
    changed_passwd = _sync_pam_file(
        pam_dir / "passwd",
        (("password", PASSWD_PASSWORD_LINE),),
    )
    return changed_greetd or changed_passwd


def main() -> int:
    parser = argparse.ArgumentParser(description="Idempotently wire pam_oo7.so into greetd and passwd PAM configs.")
    parser.add_argument("--root", type=Path, default=Path("/"), help="Filesystem root prefix (default: /)")
    args = parser.parse_args()
    sync_oo7_pam(args.root)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
