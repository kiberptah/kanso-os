#!/usr/bin/env python3
"""Resolve a proposed archive date against this host without changing Pacman state."""

import argparse
import datetime
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REPOS = ("core", "kanso", "extra", "multilib")


def archive_date(value):
    try:
        date = datetime.datetime.strptime(value, "%Y/%m/%d").date()
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected YYYY/MM/DD") from error
    if date.strftime("%Y/%m/%d") != value:
        raise argparse.ArgumentTypeError("expected YYYY/MM/DD")
    return value


def servers(settings, date):
    return {
        repo: settings["KANSO_REPO_URL"] if repo == "kanso" else
        f"{settings['ALA_BASE_URL']}/{date}/{repo}/os/x86_64"
        for repo in REPOS
    }


def run(*args):
    return subprocess.check_output(args, text=True, env=dict(os.environ, LC_ALL="C"))


def review(directory, urls):
    sync = directory / "sync"
    sync.mkdir()
    (directory / "local").symlink_to("/var/lib/pacman/local")
    config = directory / "pacman.conf"
    config.write_text("[options]\nArchitecture = x86_64\nSigLevel = Required DatabaseOptional\n" + "".join(
        f"[{repo}]\nServer = {url}\n" for repo, url in urls.items()
    ))
    for repo, url in urls.items():
        subprocess.run(["curl", "-q", "-fsSL", "--proto", "=https", "--max-time", "90",
                        "--retry", "2", "-o", sync / f"{repo}.db", f"{url}/{repo}.db"],
                       check=True)
    pacman = ["pacman", "--config", config, "--dbpath", directory]
    available = set()
    for repo in urls:
        names = run(*pacman, "-Slq", repo).splitlines()
        if not names:
            raise ValueError(f"empty repository: {repo}")
        available.update(names)
    installed = dict(line.split() for line in run(*pacman, "-Q").splitlines())
    plan = run(*pacman, "-Sup", "--noconfirm", "--print-format", "%r %n %v %s")
    targets = []
    total = 0
    for line in plan.splitlines():
        repo, name, version, size = line.split()
        targets.append(dict(repo=repo, name=name, old=installed.get(name), version=version))
        total += int(size)
        print(f"{repo}/{name} {installed.get(name, '(new)')} -> {version}")
    print(f"{len(plan.splitlines())} targets, {total / 2**20:.1f} MiB to download")
    print("Installed packages absent from the candidate repositories:")
    missing = sorted(installed.keys() - available)
    for name in missing:
        print(name, installed[name])
    print("Metadata preview only. Package integrity, security and VM checks remain required.")


    return dict(installed=installed, missing=missing, targets=targets, download_bytes=total)


def settings_from(root):
    return {key: value.strip('"') for key, value in (
        line.split("=", 1) for line in (root / "snapshot.env").read_text().splitlines()
        if line and not line.startswith("#"))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("date", type=archive_date, metavar="YYYY/MM/DD")
    args = parser.parse_args()
    if os.geteuid() == 0:
        parser.error("run as an unprivileged user")
    settings = settings_from(ROOT)
    print(f"Project pin {settings['SNAPSHOT_DATE']}, candidate {args.date}, published [kanso]")
    with tempfile.TemporaryDirectory(prefix="kanso-review-") as directory:
        review(Path(directory), servers(settings, args.date))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Snapshot review incomplete: {error}")
