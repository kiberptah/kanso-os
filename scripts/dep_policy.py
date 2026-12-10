#!/usr/bin/env python3
"""Kanso OS — Shared GNOME/KDE dependency-bleed policy & airtight .pkg.tar.* auditor.

Single source of truth imported by scripts/lint.py and invoked by scripts/check-pkg-deps.sh.
Audits direct .PKGINFO dependencies and (when --dbpath is provided) full transitive dependency
closures directly from Pacman sync/*.db tarballs with libalpm vercmp semantics:
  - Fails closed on forbidden GNOME/KDE dependencies (direct or transitive).
  - Fails closed on missing direct/transitive dependencies or unsatisfied version constraints.
  - Audits transitive closures beneath allowlisted live-only packages (so e.g. calamares ->
    libadwaita still fails even with --allow-live-only).
  - Explicitly allowlists ONLY the resolved parent edge `kvantum -> kwindowsystem`
    (never direct kwindowsystem on any target package, and never via any other parent).
"""

from __future__ import annotations

import argparse
import io
import re
import shutil
import subprocess
import sys
import tarfile
from collections import deque
from dataclasses import dataclass
from pathlib import Path

# Canonical Arch KDE Frameworks 6 member packages (from `pacman -Sg kf6`).
KF6_MEMBER_NAMES: tuple[str, ...] = (
    "attica",
    "baloo",
    "bluez-qt",
    "breeze-icons",
    "frameworkintegration",
    "kapidox",
    "karchive",
    "kauth",
    "kbookmarks",
    "kcalendarcore",
    "kcmutils",
    "kcodecs",
    "kcolorscheme",
    "kcompletion",
    "kconfig",
    "kconfigwidgets",
    "kcontacts",
    "kcoreaddons",
    "kcrash",
    "kdav",
    "kdbusaddons",
    "kdeclarative",
    "kded",
    "kdesu",
    "kdnssd",
    "kdoctools",
    "kfilemetadata",
    "kglobalaccel",
    "kguiaddons",
    "kholidays",
    "ki18n",
    "kiconthemes",
    "kidletime",
    "kimageformats",
    "kio",
    "kirigami",
    "kitemmodels",
    "kitemviews",
    "kjobwidgets",
    "kmime",
    "knewstuff",
    "knotifications",
    "knotifyconfig",
    "kpackage",
    "kparts",
    "kpeople",
    "kplotting",
    "kpty",
    "kquickcharts",
    "krunner",
    "kservice",
    "kstatusnotifieritem",
    "ksvg",
    "ktexteditor",
    "ktexttemplate",
    "ktextwidgets",
    "kunitconversion",
    "kwallet",
    "kwayland",
    "kwidgetsaddons",
    "kwindowsystem",
    "kxmlgui",
    "modemmanager-qt",
    "networkmanager-qt",
    "oxygen-icons",
    "oxygen-icons-svg",
    "prison",
    "purpose",
    "qqc2-desktop-style",
    "solid",
    "sonnet",
    "syndication",
    "syntax-highlighting",
    "threadweaver",
)

# Canonical forbidden target dependency patterns (must stay synced with AGENTS.md).
FORBIDDEN_PATTERNS: tuple[re.Pattern[str], ...] = tuple(
    re.compile(p)
    for p in (
        r"^plasma($|-)",
        r"^kwin($|-)",
        r"^kio($|-)",
        r"^kinit$",
        r"^kded($|[0-9-])",
        r"^kf5($|-)",
        r"^kf6($|-)",
        *(rf"^{re.escape(name)}($|-)" for name in KF6_MEMBER_NAMES),
        r"^discover$",
        r"^konsole$",
        r"^dolphin$",
        r"^systemsettings$",
        r"^sddm($|-)",
        r"^kpmcore$",
        r"^calamares($|-)",
        r"^gnome-shell($|-)",
        r"^gnome-session($|-)",
        r"^gnome-control-center$",
        r"^gnome-software($|-)",
        r"^gnome-desktop($|-)",
        r"^gdm($|-)",
        r"^mutter($|-)",
        r"^nautilus$",
        r"^file-roller$",
        r"^libadwaita($|-)",
        r"^packagekit($|-)",
    )
)

# Live-ISO-only installer packages (calamares, kpmcore, and their required KF6 libraries).
# GNOME desktop packages and full Plasma/KDE apps remain forbidden even in live-only scope.
LIVE_ONLY_ALLOWED: frozenset[str] = frozenset(
    {
        "calamares",
        "kpmcore",
        "kcoreaddons",
        "kconfig",
        "ki18n",
        "kwidgetsaddons",
        "kauth",
        "kcodecs",
        "kcolorscheme",
        "kconfigwidgets",
        "kcrash",
        "kdbusaddons",
        "kguiaddons",
        "kiconthemes",
        "kitemviews",
        "kjobwidgets",
        "kpackage",
        "kparts",
        "kservice",
        "kwindowsystem",
        "kxmlgui",
        "solid",
    }
)

# Explicit transitive-only allowlist (AGENTS.md Section 2): (parent_pkgname, child_pkgname).
ALLOWED_TRANSITIVE_EDGES: frozenset[tuple[str, str]] = frozenset(
    {
        ("kvantum", "kwindowsystem"),
    }
)

_DEP_RE = re.compile(r"^([^<>=:\s]+)(?:(>=|<=|=|>|<)([^:\s]+))?")


def strip_dep_name(dep: str) -> str:
    """Extract the bare package name from a Pacman depend/provides string."""
    return re.split(r"[<>=:]", dep.strip(), maxsplit=1)[0]


def parse_dep(dep_raw: str) -> tuple[str, str | None, str | None]:
    """Parse `name[op version]` into (name, op, version)."""
    m = _DEP_RE.match(dep_raw.strip())
    if not m:
        return dep_raw.strip(), None, None
    return m.group(1), m.group(2), m.group(3)


def is_forbidden_pkg(pkg: str) -> bool:
    name = strip_dep_name(pkg)
    if not name:
        return False
    return any(pat.match(name) for pat in FORBIDDEN_PATTERNS)


def is_live_only_allowed(pkg: str) -> bool:
    name = strip_dep_name(pkg)
    return name in LIVE_ONLY_ALLOWED


# --- Exact libalpm `alpm_pkg_vercmp` implementation ---

def _split_evr(ver: str) -> tuple[str, str, str | None]:
    epoch = "0"
    rest = ver
    if ":" in rest:
        ep, after = rest.split(":", 1)
        if ep.isdigit():
            epoch = ep
            rest = after
    pkgrel: str | None = None
    if "-" in rest:
        pkgver, pkgrel = rest.rsplit("-", 1)
    else:
        pkgver = rest
    return epoch, pkgver, pkgrel


def _rpmvercmp(a: str, b: str) -> int:
    if a == b:
        return 0
    ia, ib = 0, 0
    la, lb = len(a), len(b)
    while ia < la and ib < lb:
        while ia < la and not a[ia].isalnum():
            ia += 1
        while ib < lb and not b[ib].isalnum():
            ib += 1
        if ia == la or ib == lb:
            break
        if a[ia].isdigit():
            sa = ia
            while ia < la and a[ia].isdigit():
                ia += 1
            sb = ib
            while ib < lb and b[ib].isdigit():
                ib += 1
            if sb == ib:
                return 1  # numeric > alpha
            na = a[sa:ia].lstrip("0")
            nb = b[sb:ib].lstrip("0")
            if len(na) != len(nb):
                return 1 if len(na) > len(nb) else -1
            if na != nb:
                return 1 if na > nb else -1
        else:
            sa = ia
            while ia < la and a[ia].isalpha():
                ia += 1
            sb = ib
            while ib < lb and b[ib].isalpha():
                ib += 1
            if sb == ib:
                return -1  # alpha < numeric
            seg_a, seg_b = a[sa:ia], b[sb:ib]
            if seg_a != seg_b:
                return 1 if seg_a > seg_b else -1

    if ia == la and ib == lb:
        return 0
    if ia == la:
        # Remaining alpha on b means a > b (e.g. 1.0 > 1.0a); remaining non-alpha/digit means a < b
        return 1 if b[ib].isalpha() else -1
    return -1 if a[ia].isalpha() else 1


def vercmp(a: str, b: str) -> int:
    """Compare two Arch package version strings using libalpm rules (-1, 0, 1)."""
    if a == b:
        return 0
    ea, va, ra = _split_evr(a)
    eb, vb, rb = _split_evr(b)
    cmp_e = _rpmvercmp(ea, eb)
    if cmp_e != 0:
        return cmp_e
    cmp_v = _rpmvercmp(va, vb)
    if cmp_v != 0:
        return cmp_v
    if ra is None or rb is None:
        return 0
    return _rpmvercmp(ra, rb)


def satisfies_constraint(provided_ver: str | None, op: str | None, req_ver: str | None) -> bool:
    if op is None or req_ver is None:
        return True
    if provided_ver is None:
        return False
    c = vercmp(provided_ver, req_ver)
    if op == "=":
        return c == 0
    if op == ">=":
        return c >= 0
    if op == "<=":
        return c <= 0
    if op == ">":
        return c > 0
    if op == "<":
        return c < 0
    return False


@dataclass(frozen=True)
class PkgRecord:
    name: str
    version: str
    depends: tuple[str, ...]
    provides: tuple[str, ...]


class SyncDb:
    """In-memory Pacman sync DB with repo-priority package & virtual-provider resolution."""

    def __init__(self) -> None:
        self.by_name: dict[str, PkgRecord] = {}
        self.providers: dict[str, list[tuple[PkgRecord, str | None]]] = {}

    def add(self, rec: PkgRecord, *, override: bool = False) -> None:
        if not override and rec.name in self.by_name:
            return
        self.by_name[rec.name] = rec
        # Register exact name first
        self.providers.setdefault(rec.name, []).insert(0, (rec, rec.version)) if override else self.providers.setdefault(
            rec.name, []
        ).append((rec, rec.version))
        for prov in rec.provides:
            pname, op, pver = parse_dep(prov)
            ver = pver if op == "=" else None
            bucket = self.providers.setdefault(pname, [])
            if override:
                bucket.insert(0, (rec, ver))
            else:
                bucket.append((rec, ver))

    def resolve(self, dep_raw: str) -> PkgRecord | None:
        name, op, req_ver = parse_dep(dep_raw)
        # 1. Exact package name match first (matching libalpm preference)
        exact = self.by_name.get(name)
        if exact is not None and satisfies_constraint(exact.version, op, req_ver):
            return exact
        # 2. Virtual providers in repo priority order
        for rec, pver in self.providers.get(name, ()):
            if satisfies_constraint(pver, op, req_ver):
                return rec
        return None


def _parse_desc(text: str) -> PkgRecord | None:
    sections: dict[str, list[str]] = {}
    current: str | None = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            current = None
            continue
        if line.startswith("%") and line.endswith("%") and len(line) > 2:
            current = line[1:-1]
            sections.setdefault(current, [])
            continue
        if current is not None:
            sections[current].append(line)
    names = sections.get("NAME")
    versions = sections.get("VERSION")
    if not names or not versions:
        return None
    return PkgRecord(
        name=names[0],
        version=versions[0],
        depends=tuple(sections.get("DEPENDS", ())),
        provides=tuple(sections.get("PROVIDES", ())),
    )


def _repos_from_pacman_conf(pacman_conf: Path) -> list[str]:
    repos: list[str] = []
    for raw in pacman_conf.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if line.startswith("[") and line.endswith("]"):
            sec = line[1:-1].strip()
            if sec and sec != "options" and sec not in repos:
                repos.append(sec)
    return repos


def _open_db_tar(db_file: Path) -> tarfile.TarFile:
    try:
        return tarfile.open(db_file, "r:*")
    except tarfile.ReadError:
        if shutil.which("zstd"):
            raw = subprocess.check_output(["zstd", "-dc", str(db_file)])
            return tarfile.open(fileobj=io.BytesIO(raw), mode="r:")
        raise


def load_sync_db(dbpath: Path, pacman_conf: Path | None = None) -> SyncDb:
    sync_dir = dbpath / "sync"
    if not sync_dir.is_dir():
        raise FileNotFoundError(f"Pacman sync DB directory not found: {sync_dir}")

    db_files: list[Path] = []
    if pacman_conf is not None and pacman_conf.is_file():
        for repo in _repos_from_pacman_conf(pacman_conf):
            cand = sync_dir / f"{repo}.db"
            if cand.is_file():
                db_files.append(cand)
    if not db_files:
        db_files = sorted(sync_dir.glob("*.db"))
    if not db_files:
        raise FileNotFoundError(f"No sync/*.db files found under: {sync_dir}")

    db = SyncDb()
    for db_file in db_files:
        with _open_db_tar(db_file) as tf:
            for member in tf:
                if not member.isfile() or not member.name.endswith("/desc"):
                    continue
                fh = tf.extractfile(member)
                if fh is None:
                    continue
                rec = _parse_desc(fh.read().decode("utf-8", "replace"))
                if rec is not None:
                    db.add(rec)
    return db


def read_pkginfo(pkg_path: Path) -> PkgRecord:
    if shutil.which("bsdtar") is None:
        raise RuntimeError("bsdtar (libarchive) is required to inspect .PKGINFO")
    proc = subprocess.run(
        ["bsdtar", "-xOqf", str(pkg_path), ".PKGINFO"],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"Failed to read .PKGINFO from {pkg_path}: {proc.stderr.strip()}")
    pkgname = ""
    pkgver = ""
    depends: list[str] = []
    provides: list[str] = []
    for raw in proc.stdout.splitlines():
        if " = " not in raw:
            continue
        key, val = raw.split(" = ", 1)
        key = key.strip()
        val = val.strip()
        if key == "pkgname":
            pkgname = val
        elif key == "pkgver":
            pkgver = val
        elif key == "depend" and val:
            depends.append(val)
        elif key == "provides" and val:
            provides.append(val)
    if not pkgname:
        raise RuntimeError(f"Missing pkgname in .PKGINFO of {pkg_path}")
    return PkgRecord(
        name=pkgname,
        version=pkgver or "0-1",
        depends=tuple(depends),
        provides=tuple(provides),
    )


def audit_packages(
    pkg_paths: list[Path],
    *,
    allow_live_only: bool = False,
    dbpath: Path | None = None,
    pacman_conf: Path | None = None,
) -> tuple[list[str], bool]:
    """Audit built .pkg.tar.* archives; return (error_messages, transitive_audited)."""
    errors: list[str] = []
    parsed: list[tuple[Path, PkgRecord]] = []

    for pkg_path in pkg_paths:
        if not pkg_path.is_file():
            errors.append(f"Package archive not found: {pkg_path}")
            continue
        try:
            rec = read_pkginfo(pkg_path)
        except RuntimeError as exc:
            errors.append(str(exc))
            continue
        parsed.append((pkg_path, rec))

    sync_db: SyncDb | None = None
    transitive_audited = False
    if dbpath is not None:
        if not dbpath.is_dir():
            errors.append(f"Pacman DB path not found: {dbpath}")
            return errors, False
        try:
            sync_db = load_sync_db(dbpath, pacman_conf)
        except Exception as exc:  # noqa: BLE001
            errors.append(f"Failed to load Pacman sync DB at {dbpath}: {exc}")
            return errors, False
        # Overlay current audit batch packages so sibling/updated provides resolve cleanly
        for _, rec in parsed:
            sync_db.add(rec, override=True)
        transitive_audited = True

    for pkg_path, rec in parsed:
        for dep_raw in rec.depends:
            dep_name = strip_dep_name(dep_raw)

            # 1. Direct dependency check (kwindowsystem is NEVER allowed as a direct target dep)
            if is_forbidden_pkg(dep_name):
                if not (allow_live_only and is_live_only_allowed(dep_name)):
                    errors.append(
                        f"{rec.name} ({pkg_path}) has forbidden direct GNOME/KDE dependency: {dep_raw}"
                    )
                    # Still audit transitive deps below if DB is present? No need to double-report direct failure;
                    # if allow_live_only permitted it, we MUST fall through and audit its closure!
                    continue

            # 2. Full transitive closure check (fails closed on missing/unsatisfied deps & forbidden edges)
            if sync_db is None:
                continue

            root_pkg = sync_db.resolve(dep_raw)
            if root_pkg is None:
                errors.append(
                    f"{rec.name} ({pkg_path}) has unresolved direct dependency '{dep_raw}' in DB '{dbpath}'"
                )
                continue

            # Catch a clean-named virtual provide resolving directly to a forbidden package
            if is_forbidden_pkg(root_pkg.name):
                if not (allow_live_only and is_live_only_allowed(root_pkg.name)):
                    errors.append(
                        f"{rec.name} ({pkg_path}) direct dependency '{dep_raw}' resolves to forbidden package '{root_pkg.name}'"
                    )
                    continue

            queue: deque[PkgRecord] = deque([root_pkg])
            expanded: set[str] = {root_pkg.name}
            checked_edges: set[tuple[str, str]] = set()

            while queue:
                parent = queue.popleft()
                for child_dep_raw in parent.depends:
                    edge_key = (parent.name, child_dep_raw)
                    if edge_key in checked_edges:
                        continue
                    checked_edges.add(edge_key)

                    child_pkg = sync_db.resolve(child_dep_raw)
                    if child_pkg is None:
                        errors.append(
                            f"{rec.name} ({pkg_path}) has unresolved transitive dependency via '{dep_raw}': "
                            f"{parent.name} -> {child_dep_raw}"
                        )
                        continue

                    if is_forbidden_pkg(child_pkg.name):
                        live_ok = allow_live_only and is_live_only_allowed(child_pkg.name)
                        edge_ok = (parent.name, child_pkg.name) in ALLOWED_TRANSITIVE_EDGES
                        if not live_ok and not edge_ok:
                            via_note = (
                                f" (via {child_dep_raw})"
                                if strip_dep_name(child_dep_raw) != child_pkg.name
                                else ""
                            )
                            errors.append(
                                f"{rec.name} ({pkg_path}) pulls forbidden transitive GNOME/KDE dependency "
                                f"via '{dep_raw}': {parent.name} -> {child_pkg.name}{via_note}"
                            )

                    if child_pkg.name not in expanded:
                        expanded.add(child_pkg.name)
                        queue.append(child_pkg)

    return errors, transitive_audited


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="check-pkg-deps.sh",
        description="Kanso OS post-build .pkg.tar.* GNOME/KDE dependency-bleed guard",
    )
    parser.add_argument(
        "--allow-live-only",
        action="store_true",
        help="Allow Calamares/kpmcore and their live-only KF6 libraries (still audits their transitive closures)",
    )
    parser.add_argument(
        "--dbpath",
        type=Path,
        default=None,
        help="Pacman DB path (containing sync/*.db) for fail-closed transitive dependency auditing",
    )
    parser.add_argument(
        "--config",
        type=Path,
        default=None,
        help="Optional pacman.conf specifying repository priority order alongside --dbpath",
    )
    parser.add_argument("pkgs", nargs="+", type=Path, help=".pkg.tar.* archive(s) to audit")
    args = parser.parse_args(argv)

    errors, transitive_audited = audit_packages(
        args.pkgs,
        allow_live_only=args.allow_live_only,
        dbpath=args.dbpath,
        pacman_conf=args.config,
    )
    if errors:
        for err in errors:
            print(f"[FAIL] {err}", file=sys.stderr)
        return 1

    if args.dbpath is not None and transitive_audited:
        print(
            f"[PASS] Post-build dependency-bleed guard passed "
            f"({len(args.pkgs)} package(s) audited, direct + transitive via {args.dbpath})."
        )
    else:
        print(f"[PASS] Post-build dependency-bleed guard passed ({len(args.pkgs)} package(s) audited).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
