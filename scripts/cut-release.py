#!/usr/bin/env python3
"""Build and test an immutable candidate; publication requires an explicit separate action."""
import argparse
from datetime import date, timedelta
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RELEASES = ROOT / "build/releases"
review = runpy.run_path(str(ROOT / "scripts/review-snapshot.py"))


def command(*args, cwd=ROOT):
    subprocess.run(args, cwd=cwd, check=True)


def git(*args, cwd=ROOT):
    return subprocess.check_output(["git", *args], cwd=cwd, text=True).strip()


def require(valid, message):
    if not valid:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write(path, obj):
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def bump(text):
    def increment(m):
        parts = m[1].split(".")
        parts[-1] = str(int(parts[-1]) + 1)
        return "pkgrel=" + ".".join(parts)
    result, count = re.subn(r"(?m)^pkgrel=(\d+(?:\.\d+)?)$", increment, text)
    require(count == 1, "expected one numeric pkgrel")
    return result


def prepare(src, pin, candidate):
    require(pin < candidate, "candidate must advance the released pin")
    settings = review["settings_from"](src)
    require(settings["SNAPSHOT_DATE"] == pin, "source pin changed")
    version = candidate.replace("/", ".") + "-dev"
    env = src / "snapshot.env"
    env.write_text(env.read_text().replace(f'SNAPSHOT_DATE="{pin}"', f'SNAPSHOT_DATE="{candidate}"')
                   .replace(f'KANSO_VERSION="{settings["KANSO_VERSION"]}"', f'KANSO_VERSION="{version}"'))
    for path in (src / "packages").glob("*/PKGBUILD"):
        text = path.read_text()
        if path.parent.name == "kanso-mirrorlist":
            text = text.replace(f"_snapshot_date='{pin}'", f"_snapshot_date='{candidate}'")
            text = text.replace("pkgver=" + pin.replace("/", "."), "pkgver=" + candidate.replace("/", "."))
            text = re.sub(r"(?m)^pkgrel=\S+$", "pkgrel=1", text)
            require(f"_snapshot_date='{candidate}'" in text and
                    "pkgver=" + candidate.replace("/", ".") in text, "mirrorlist recipe mismatch")
        else:
            text = bump(text)
        path.write_text(text)
    for path in [src / "archiso/profiledef.sh", src / "archiso/airootfs/etc/os-release"]:
        path.write_text(path.read_text().replace(settings["KANSO_VERSION"], version))
    return version


def iso(src):
    files = list((src / "out").glob("kanso-os-*.iso"))
    require(len(files) == 1, f"expected one ISO in {src}/out")
    return files[0]


def build_iso(src):
    command("make", "lint-strict", cwd=src)
    command("make", "repo", cwd=src)
    command("make", "iso", cwd=src)
    return iso(src)


def previous_iso(work, pin):
    previous = work / "previous.iso"
    record = ROOT / "release/manifests" / (pin.replace("/", "-") + ".json")
    cached = RELEASES / pin.replace("/", "-") / "source"
    if record.exists() and (cached / "out").is_dir():
        image = iso(cached)
        require(digest(image) == json.loads(record.read_text())["iso_sha256"], "previous ISO hash mismatch")
        previous.symlink_to(image)
        return
    # Bootstrap the initial test baseline at the old pin. Later use the tagged release tree.
    baseline = work / "baseline"
    command("git", "clone", "--local", "--no-hardlinks", ROOT, baseline)
    if record.exists():
        command("git", "checkout", "--detach", "kanso-" + pin.replace("/", "-"), cwd=baseline)
    require(review["settings_from"](baseline)["SNAPSHOT_DATE"] == pin, "wrong baseline pin")
    previous.symlink_to(build_iso(baseline))


def inventory(work):
    src = work / "source"
    repo = src / "build/repo-public/x86_64"
    require((repo / "kanso.db").is_file() and any(repo.glob("*.pkg.tar.zst")), "empty public repo")
    require(not git("status", "--porcelain", cwd=src), "candidate sources changed")
    return dict(source=git("rev-parse", "HEAD", cwd=src),
                iso_sha256=digest(iso(src)), baseline_sha256=digest(work / "previous.iso"),
                repository={p.name: digest(p) for p in sorted(repo.iterdir()) if p.is_file()},
                audit_sha256=digest(work / "audit.json"), notes_sha256=digest(work / "notes.md"))


def build(work, candidate, pin, base):
    require(shutil.disk_usage(ROOT).free >= 50 * 2**30, "less than 50 GiB free for builds")
    command("python3", "scripts/release_vm.py", "--preflight")
    if work.exists():
        require(not work.is_symlink(), "invalid release directory")
        archive = Path(tempfile.mkdtemp(prefix=work.name + "-prior-", dir=work.parent))
        work.rename(archive / "attempt")
        print(f"Preserved previous attempt in {archive}")
    work.mkdir()
    command("python3", "scripts/ai-audit.py", candidate, "--output", work)
    previous_iso(work, pin)
    require(shutil.disk_usage(ROOT).free >= 50 * 2**30, "less than 50 GiB free after baseline")
    src = work / "source"
    command("git", "clone", "--local", "--no-hardlinks", ROOT, src)
    require(git("rev-parse", "HEAD", cwd=src) == base, "source changed during build")
    version = prepare(src, pin, candidate)
    fragments = sorted(p for p in (src / ".changes").glob("*.md") if p.name != "README.md")
    notes = src / "release/notes" / (work.name + ".md")
    notes.parent.mkdir(exist_ok=True)
    notes.write_text(f"# Kanso OS {version}\n\nArch snapshot {pin} → {candidate}\n\n" +
                     "\n".join(p.read_text().strip() for p in fragments) + "\n")
    for fragment in fragments:
        fragment.unlink()
    command("git", "add", "-A", cwd=src)
    command("git", "commit", "-qm", f"chore(release): prepare {version}", cwd=src)
    build_iso(src)
    command("bash", "scripts/publish-repo.sh", "--dry-run", cwd=src)
    write(work / "build.json", dict(base=base, pin=pin, candidate=candidate,
                                    tools=subprocess.check_output(["pacman", "-Q", "archiso", "devtools",
                                          "qemu-system-x86", "edk2-ovmf", "pacman"], text=True).splitlines(),
                                    **inventory(work)))


def verify(work, candidate, pin, base):
    record = json.loads((work / "build.json").read_text())
    require((record["candidate"], record["pin"], record["base"]) == (candidate, pin, base),
            "candidate or source changed; rebuild")
    require(all(record.get(k) == v for k, v in inventory(work).items()), "artifact mismatch; rebuild")
    return record


def test(work, candidate, pin, base):
    passed = work / "passed.json"
    passed.unlink(missing_ok=True)
    record = verify(work, candidate, pin, base)
    src = work / "source"
    logs = Path(tempfile.mkdtemp(prefix="logs-", dir=work))
    command("bash", "scripts/smoke-test-vm.sh", "--iso", iso(src), "--previous", work / "previous.iso",
            "--pin", candidate, "--previous-pin", pin, "--repo", src / "build/repo-public/x86_64",
            "--logs", logs)
    require(record == verify(work, candidate, pin, base), "changed during VM tests")
    write(passed, dict(build=record, logs=logs.name, evidence=evidence(logs)))


def evidence(logs):
    from release_vm import CASES, steps
    result = {}
    for mode, fs in CASES:
        for step in steps(mode):
            log = logs / f"{mode}-{fs}-{step}.log"
            require(re.search(rf"(?m)^KANSO-PASS {step} [a-f0-9]{{32}}$", log.read_text(errors="replace")),
                    f"missing pass in {log}")
            result[log.name] = digest(log)
    return result


def publish(work, candidate, pin, base):
    record = verify(work, candidate, pin, base)
    passed = json.loads((work / "passed.json").read_text())
    require(passed["build"] == record and passed["evidence"] == evidence(work / passed["logs"]),
            "missing or stale VM results")
    require(git("ls-remote", "origin", "refs/heads/main").split()[0] == base,
            "remote main differs from the tested base")
    src = work / "source"
    tag = "kanso-" + work.name
    command("bash", "scripts/publish-repo.sh", "--dry-run", cwd=src)
    pages = src / "build/gh-pages"
    # Keep machine-specific audit inventory and serial logs private.
    manifest = src / "release/manifests" / (work.name + ".json")
    manifest.parent.mkdir(exist_ok=True)
    write(manifest, dict(**record, vm_checks=passed["evidence"]))
    shutil.copy(manifest, pages / "release.json")
    shutil.copy(src / "release/notes" / (work.name + ".md"), pages / "notes.md")
    command("git", "add", manifest, cwd=src)
    command("git", "commit", "-qm", f"chore(release): record {candidate} verification", cwd=src)
    command("git", "fetch", src, "HEAD")
    release = git("rev-parse", "FETCH_HEAD")
    command("git", "fetch", "origin", "gh-pages")
    parent = git("rev-parse", "FETCH_HEAD")
    # Create a new Pages tree with the deployed commit as parent, without a force push.
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, GIT_INDEX_FILE=str(Path(tmp) / "index"))
        cmd = ["git", "--git-dir", git("rev-parse", "--absolute-git-dir"), "--work-tree", str(pages)]
        subprocess.run([*cmd, "add", "-f", "-A", "."], cwd=pages, env=env, check=True)
        tree = subprocess.check_output([*cmd, "write-tree"], cwd=pages, env=env, text=True).strip()
    page = git("commit-tree", tree, "-p", parent, "-m", f"repo: publish {tag}")
    require(git("rev-parse", "HEAD") == base and not git("status", "--porcelain"), "main changed")
    command("git", "push", "--atomic", "origin", f"{release}:refs/heads/main",
            f"{release}:refs/tags/{tag}", f"{page}:refs/heads/gh-pages")
    command("git", "merge", "--ff-only", release)
    if not git("tag", "--list", tag):
        command("git", "tag", tag, release)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["plan", "build", "test", "release", "publish"])
    parser.add_argument("candidate", type=review["archive_date"], nargs="?",
                        default=(date.today() - timedelta(days=3)).strftime("%Y/%m/%d"))
    args = parser.parse_args()
    require(os.geteuid() != 0, "run as a non-root builder")
    pin = review["settings_from"](ROOT)["SNAPSHOT_DATE"]
    require(pin < args.candidate < date.today().strftime("%Y/%m/%d"), "choose a newer completed day")
    require(git("branch", "--show-current") == "main" and not git("status", "--porcelain"),
            "release from a clean main checkout")
    base = git("rev-parse", "HEAD")
    RELEASES.mkdir(parents=True, exist_ok=True)
    work = RELEASES / args.candidate.replace("/", "-")
    with (RELEASES / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action == "plan":
            with tempfile.TemporaryDirectory() as tmp:
                src = Path(tmp) / "source"
                command("git", "clone", "--quiet", "--local", "--no-hardlinks", ROOT, src)
                prepare(src, pin, args.candidate)
                command("python3", "scripts/lint.py", "--strict", cwd=src)
                print(git("diff", "--shortstat", cwd=src))
            return
        context = work, args.candidate, pin, base
        if args.action in ("build", "release"):
            build(*context)
        if args.action in ("test", "release"):
            test(*context)
        if args.action == "publish":
            publish(*context)
        print(f"{args.action} complete: {work}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as exc:
        sys.exit(f"Release stopped: {exc}")
