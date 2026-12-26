#!/usr/bin/python3
"""Compile host LC_TIME variants for Kanso's regional format presets."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path("/usr/lib/locale")
SOURCES = Path("/usr/share/i18n/locales")
REGIONS = ("en_US", "en_GB", "en_SE", "de_DE", "ru_RU")
NAMES = ("day", "abday", "mon", "abmon", "alt_mon", "ab_alt_mon")


def names(display):
    # Read compiled names so glibc handles copy directives and inflected months.
    data = subprocess.check_output(
        ["locale", "-k", *NAMES], env={"LC_ALL": display, "PATH": "/usr/bin"},
        encoding="utf-8",
    )
    fields = []
    for line in data.splitlines():
        key, value = line.split("=", 1)
        values = value.strip('"').split(";")
        if key not in NAMES or len(values) != (7 if key.endswith("day") else 12):
            raise ValueError(f"Unexpected locale data for {display}: {key}")
        fields.append(key + " " + ";".join(
            '"' + "".join(f"<U{ord(c):04X}>" for c in word) + '"' for word in values
        ))
    return "\n".join(fields)


def compile_time(root, region, display, words):
    source = (SOURCES / region).read_text(encoding="utf-8")
    # All Kanso presets use slash continuations. Preserve the region's clock,
    # calendar, date patterns and week boundaries verbatim.
    section = source.split("\nLC_TIME\n", 1)[1].split("\nEND LC_TIME", 1)[0]
    lines = [line for line in section.replace("/\n", "").splitlines()
             if not line.split() or line.split()[0] not in NAMES]
    data = "comment_char %\nescape_char /\nLC_TIME\n" + words + "\n" + "\n".join(lines) + "\nEND LC_TIME\n"
    dest = root / f"{region}.utf8@kanso_{display}"
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        out = Path(tmp) / "locale"
        proc = subprocess.run(
            ["localedef", "-c", "-f", "UTF-8", "-i", "-", str(out)],
            input=data, encoding="utf-8", stderr=subprocess.PIPE,
            env={"LC_ALL": "C", "PATH": "/usr/bin"},
        )
        # localedef warns about each intentionally omitted category.
        if proc.returncode not in (0, 1) or any(
            not line.startswith("[warning] No definition for LC_") for line in proc.stderr.splitlines()
        ):
            raise RuntimeError(f"{display} / {region}: {proc.stderr}")
        dest.mkdir(mode=0o755, exist_ok=True)
        os.replace(out / "LC_TIME", dest / "LC_TIME")


def main():
    os.umask(0o022)
    installed = subprocess.check_output(["locale", "-a"], encoding="utf-8").splitlines()
    for code in installed:
        if not re.fullmatch(r"[a-z]{2,3}_[A-Z]{2}\.utf8", code):
            continue
        display = code.split(".")[0]
        words = names(code)
        for region in REGIONS:
            if region + ".utf8" in installed and display.split("_")[0] != region.split("_")[0]:
                compile_time(ROOT, region, display, words)


if __name__ == "__main__":
    main()
