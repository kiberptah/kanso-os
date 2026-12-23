#!/usr/bin/env python3
"""Collect read-only release evidence and draft notes. No build or install actions."""
import argparse
import contextlib
from datetime import date, timedelta
from email.utils import parsedate_to_datetime
import io
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

from dep_policy import vercmp

ROOT = Path(__file__).resolve().parents[1]
review = runpy.run_path(str(ROOT / "scripts/review-snapshot.py"))
NEWS = "https://archlinux.org/feeds/news/"
SECURITY = "https://security.archlinux.org/all.json"
RISK = re.compile(r"(linux($|-)|nvidia|lib32-nvidia|mesa|lib32-mesa|wlroots|wayfire|pixdecor|"
                  r"glibc|systemd|openssl|firefox|chromium|sudo|pacman|archlinux-keyring|llvm-libs)")


def fetch(url):
    return subprocess.check_output(["curl", "-q", "-fsSL", "--proto", "=https", "--retry", "2",
                                    "--max-time", "60", "--max-filesize", "33554432", url])


def news_since(xml, pin):
    items = ET.fromstring(xml).findall("./channel/item")
    if not items:
        raise ValueError("empty Arch News feed")
    return [dict(title=item.findtext("title"), url=item.findtext("link"))
            for item in items if parsedate_to_datetime(item.findtext("pubDate")).strftime("%Y/%m/%d") >= pin]


def advisories(groups, plan):
    if not groups or not isinstance(groups, list):
        raise ValueError("missing Arch advisory data")
    targets = {t["name"]: t["version"] for t in plan["targets"]}
    matches = []
    for group in groups:
        fixed = group.get("fixed")
        for name in set(group["packages"]).intersection(plan["installed"]):
            current = plan["installed"][name]
            if fixed and vercmp(current, fixed) >= 0:
                continue
            matches.append(dict(name=name, group=group["name"], severity=group["severity"],
                                issues=group["issues"], fixed=fixed,
                                covered=bool(fixed and vercmp(targets.get(name, current), fixed) >= 0)))
    return sorted(matches, key=lambda m: (m["name"], m["group"]))


def audit(candidate, output):
    if os.geteuid() == 0:
        raise ValueError("run the audit as a normal user")
    settings = review["settings_from"](ROOT)
    pin = settings["SNAPSHOT_DATE"]
    if not pin <= candidate < date.today().strftime("%Y/%m/%d"):
        raise ValueError("choose a completed archive day at or after the project pin")
    commit = subprocess.check_output(["git", "-C", ROOT, "rev-parse", "HEAD"], text=True).strip()
    with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
        plan = review["review"](Path(tmp), review["servers"](settings, candidate))
    news = news_since(fetch(NEWS), pin)
    matches = advisories(json.loads(fetch(SECURITY)), plan)
    sensitive = [t for t in plan["targets"] if RISK.match(t["name"])]
    notes = [f"# Proposed Kanso snapshot {candidate}", "", f"Source {commit}, previous pin {pin}",
             f"{len(plan['targets'])} targets, {plan['download_bytes']/2**20:.1f} MiB download.",
             "", "## Review before promotion", "",
             "Check upstream security bulletins separately. Arch tracker coverage may be incomplete.",
             f"Sources: {NEWS} and {SECURITY}", ""]
    notes.extend(f"- {n['title']} {n['url']}" for n in news)
    notes.extend(f"- {m['severity']} {m['name']} {m['group']} {', '.join(m['issues'])} "
                 f"({'fix in candidate' if m['covered'] else 'review required'})" for m in matches)
    notes.extend(["", "## System and browser changes", ""])
    notes.extend(f"- {t['name']} {t['old']} → {t['version']}" for t in sensitive)
    notes.extend(["", "Absent from repositories: " + ", ".join(plan["missing"]), "", "## Kanso changes", ""])
    fragments = sorted((ROOT / ".changes").glob("*.md"))
    notes.extend(p.read_text().strip() for p in fragments if p.name != "README.md")
    output.mkdir(parents=True, exist_ok=True)
    report = dict(commit=commit, pin=pin, candidate=candidate, checked=date.today().isoformat(),
                  news=news, advisories=matches, sensitive=sensitive, **plan)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        for name, data in (("notes.md", "\n".join(notes)), ("audit.json", json.dumps(report, indent=2))):
            path = Path(tmp) / name
            path.write_text(data + "\n")
            path.replace(output / name)
    print(f"{candidate}: {len(plan['targets'])} targets, {len(news)} news items, "
          f"{len(matches)} possible advisories. Review {output / 'notes.md'}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", nargs="?", type=review["archive_date"],
                        default=(date.today() - timedelta(days=3)).strftime("%Y/%m/%d"))
    parser.add_argument("--output", type=Path, default=ROOT / "build/release-review")
    args = parser.parse_args()
    try:
        audit(args.candidate, args.output)
    except (ValueError, OSError, subprocess.CalledProcessError, ET.ParseError, KeyError) as exc:
        sys.exit(f"Audit failed, any earlier report is stale: {exc}")
