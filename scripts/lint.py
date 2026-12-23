#!/usr/bin/env python3
"""Kanso OS — Non-interactive Tier 1 static linter & architecture invariant guard.

Checks:
  1. snapshot : Validates snapshot.env schema and pinned ALA date (YYYY/MM/DD).
  2. deps     : Enforces zero GNOME/KDE dependency bleed across target packages & zero AUR pipeline references.
  3. packages : Validates PKGBUILD syntax/checksums, Wayfire ABI pins, and cross-manifest consistency.
  4. configs  : Validates INI, YAML, TOML, JSON, systemd units/presets, and CSS/rasi syntax under configs/ & calamares/.
  5. icons    : Audits single-source-of-truth Kanso icon wrapper (configs/icons/theme.toml) & 100% *-symbolic coverage.
  6. scripts  : Verifies LF line endings, Bash strict headers, shellcheck, and in-memory Python syntax (no __pycache__).
  7. changes  : Validates .changes/ changelog fragment naming and non-empty content.
  8. wayfire-ipc : Keeps Rust event subscriptions in the shared Wayfire client.
"""

from __future__ import annotations

import argparse
import configparser
import datetime as dt
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

from dep_policy import (  # noqa: E402
    FORBIDDEN_PATTERNS,
    KF6_MEMBER_NAMES,
    LIVE_ONLY_ALLOWED,
    is_forbidden_pkg,
    is_live_only_allowed,
)

LF_REQUIRED_SUFFIXES = {
    ".sh",
    ".py",
    ".conf",
    ".ini",
    ".css",
    ".rasi",
    ".patch",
    ".env",
    ".yml",
    ".yaml",
    ".toml",
    ".xml",
    ".install",
    ".override",
    ".service",
    ".path",
    ".target",
    ".preset",
}
LF_REQUIRED_NAMES = {"Makefile", "PKGBUILD", ".gitattributes", ".gitignore"}

IGNORED_DIRS = {".git", "build", "out", "work", "repo", "target", "__pycache__", ".venv", "venv"}


class LintResult:
    def __init__(self) -> None:
        self.errors: list[str] = []
        self.warnings: list[str] = []
        self.passes: list[str] = []

    def error(self, msg: str) -> None:
        self.errors.append(msg)
        print(f"[FAIL] {msg}", file=sys.stderr)

    def warn(self, msg: str) -> None:
        self.warnings.append(msg)
        print(f"[WARN] {msg}")

    def ok(self, msg: str) -> None:
        self.passes.append(msg)
        print(f"[PASS] {msg}")


def iter_repo_files(base: Path) -> list[Path]:
    found: list[Path] = []
    if not base.exists():
        return found
    for root, dirs, files in os.walk(base):
        dirs[:] = sorted(d for d in dirs if d not in IGNORED_DIRS)
        for fname in sorted(files):
            found.append(Path(root) / fname)
    return found


def check_snapshot(res: LintResult, _strict: bool) -> None:
    snap_path = REPO_ROOT / "snapshot.env"
    if not snap_path.is_file():
        res.error("snapshot.env is missing at repository root")
        return

    env: dict[str, str] = {}
    for lineno, raw in enumerate(snap_path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = re.match(r'^([A-Z0-9_]+)="([^"]*)"$', line)
        if not m:
            res.error(f"snapshot.env:{lineno}: expected KEY=\"value\" syntax, got: {line}")
            continue
        env[m.group(1)] = m.group(2)

    required = (
        "KANSO_VERSION",
        "SNAPSHOT_DATE",
        "ALA_BASE_URL",
        "GITHUB_REPO_OWNER",
        "GITHUB_REPO_NAME",
        "KANSO_REPO_NAME",
        "KANSO_LOCAL_REPO_NAME",
        "KANSO_REPO_URL",
    )
    missing = [k for k in required if not env.get(k)]
    if missing:
        res.error(f"snapshot.env missing required keys: {', '.join(missing)}")
        return

    snap_date = env["SNAPSHOT_DATE"]
    if not re.fullmatch(r"\d{4}/\d{2}/\d{2}", snap_date):
        res.error(f"snapshot.env SNAPSHOT_DATE must match YYYY/MM/DD, got: {snap_date}")
        return
    try:
        dt.datetime.strptime(snap_date, "%Y/%m/%d")
    except ValueError as exc:
        res.error(f"snapshot.env SNAPSHOT_DATE is not a valid calendar date ({snap_date}): {exc}")
        return

    for url_key in ("ALA_BASE_URL", "KANSO_REPO_URL"):
        if not env[url_key].startswith("https://"):
            res.error(f"snapshot.env {url_key} must use https://, got: {env[url_key]}")
            return

    # Verify packages/kanso-mirrorlist/PKGBUILD stays synced with SNAPSHOT_DATE
    ml_pkg = REPO_ROOT / "packages" / "kanso-mirrorlist" / "PKGBUILD"
    if ml_pkg.is_file():
        ml_text = ml_pkg.read_text(encoding="utf-8")
        m_date = re.search(r"(?m)^_snapshot_date=['\"]?([^'\"]+)['\"]?$", ml_text)
        if not m_date or m_date.group(1) != snap_date:
            found_date = m_date.group(1) if m_date else "<missing>"
            res.error(
                f"packages/kanso-mirrorlist/PKGBUILD _snapshot_date ({found_date}) "
                f"does not match snapshot.env SNAPSHOT_DATE ({snap_date})"
            )
            return

    res.ok(f"snapshot.env valid (version={env['KANSO_VERSION']}, SNAPSHOT_DATE={snap_date})")


def contains_aur_url(text: str) -> bool:
    return bool(re.search(r"aur\.archlinux\.org", text, flags=re.IGNORECASE))


def parse_pkgbuild_array(text: str, array_name: str) -> list[str] | None:
    """Parse a top-level Bash array assignment `name=(...)` from a PKGBUILD."""
    matches = list(re.finditer(rf"(?m)^\s*{re.escape(array_name)}\s*=\s*\(([^)]*)\)", text, flags=re.DOTALL))
    if not matches:
        return None
    items: list[str] = []
    for match in matches:
        body = re.sub(r"#[^\n]*", "", match.group(1))
        for token in re.findall(r"""'([^']*)'|"([^"]*)"|([^\s'"]+)""", body):
            val = next((x for x in token if x != ""), "")
            items.append(val)
    return items


def parse_pkgbuild_depends(pkgbuild_path: Path) -> tuple[bool, list[str]]:
    text = pkgbuild_path.read_text(encoding="utf-8")
    is_live_only = "# kanso:live-only" in text
    deps = parse_pkgbuild_array(text, "depends") or []
    return is_live_only, deps


def parse_pkgbuild_pkgnames(text: str, fallback: str) -> list[str]:
    arr = parse_pkgbuild_array(text, "pkgname")
    if arr:
        return arr
    m = re.search(r"""(?m)^\s*pkgname\s*=\s*['"]?([^\s'"#]+)['"]?""", text)
    return [m.group(1)] if m else [fallback]


def parse_packages_x86_64(iso_pkgs: Path) -> tuple[set[str], set[str]]:
    """Return (target_pkgs, live_only_pkgs) from archiso/packages.x86_64."""
    target_pkgs: set[str] = set()
    live_only_pkgs: set[str] = set()
    in_live_block = False
    for raw in iso_pkgs.read_text(encoding="utf-8").splitlines():
        stripped = raw.strip()
        if stripped == "# kanso:live-only-begin":
            in_live_block = True
            continue
        if stripped == "# kanso:live-only-end":
            in_live_block = False
            continue
        if not stripped or stripped.startswith("#"):
            continue
        inline_live = "# live-only" in stripped
        pkg = stripped.split("#", 1)[0].strip()
        if not pkg:
            continue
        if in_live_block or inline_live:
            live_only_pkgs.add(pkg)
        else:
            target_pkgs.add(pkg)
    return target_pkgs, live_only_pkgs


def compute_wayfire_api_fingerprint(wayfire_dir: Path, sources: list[str]) -> str:
    """Return a deterministic SHA-256 over all diff hunks touching src/api/ across Wayfire patches."""
    hasher = hashlib.sha256()
    for src in sources:
        if not src.endswith(".patch"):
            continue
        patch_path = wayfire_dir / src
        if not patch_path.is_file():
            continue
        text = patch_path.read_text(encoding="utf-8").replace("\r\n", "\n")
        if "\ndiff --git " in "\n" + text:
            chunks = re.split(r"(?m)(?=^diff --git )", text)
        else:
            chunks = re.split(r"(?m)(?=^--- )", text)
        api_chunks = [c for c in chunks if re.search(r"(?m)^\+\+\+ (?:b/)?src/api/", c)]
        if api_chunks:
            hasher.update(f"=== {src} ===\n".encode("utf-8"))
            for chunk in api_chunks:
                hasher.update(chunk.encode("utf-8"))
    return hasher.hexdigest()


def check_packages(res: LintResult, _strict: bool) -> None:
    """Validate PKGBUILD syntax/checksums, Wayfire ABI pinning, and cross-manifest consistency."""
    had_error = False
    pkg_dir = REPO_ROOT / "packages"
    pkgbuilds = sorted(pkg_dir.glob("*/PKGBUILD"))
    pkg_dirs = {pb.parent.name for pb in pkgbuilds}

    # 1. Per-PKGBUILD bash syntax, source/checksum parity, and local source hash verification
    checksum_algos = (
        ("b2sums", "blake2b"),
        ("sha512sums", "sha512"),
        ("sha256sums", "sha256"),
        ("sha1sums", "sha1"),
        ("md5sums", "md5"),
    )
    local_hashes_verified = 0
    for pb in pkgbuilds:
        rel = pb.relative_to(REPO_ROOT).as_posix()
        proc = subprocess.run(["bash", "-n", str(pb)], capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            res.error(f"{rel}: bash syntax error:\n{proc.stderr.strip()}")
            had_error = True
            continue

        text = pb.read_text(encoding="utf-8")
        sources = parse_pkgbuild_array(text, "source") or []
        found_sums: list[tuple[str, str, list[str]]] = []
        for ckey, algo in checksum_algos:
            vals = parse_pkgbuild_array(text, ckey)
            if vals is not None:
                found_sums.append((ckey, algo, vals))
        if sources and not found_sums:
            res.error(f"{rel}: defines source=() ({len(sources)} entry/entries) without any checksum array")
            had_error = True
        for ckey, algo, vals in found_sums:
            if len(vals) != len(sources):
                res.error(f"{rel}: {ckey}=() has {len(vals)} entries but source=() has {len(sources)}")
                had_error = True
                continue
            for src_entry, expected in zip(sources, vals):
                if expected == "SKIP" or any(tok in src_entry for tok in ("://", "::", "$")):
                    continue
                local_file = pb.parent / src_entry
                if not local_file.is_file():
                    continue
                actual = hashlib.new(algo, local_file.read_bytes()).hexdigest()
                local_hashes_verified += 1
                if actual != expected:
                    res.error(
                        f"{rel}: {ckey} mismatch for local source '{src_entry}' "
                        f"(expected {expected[:16]}..., got {actual[:16]}...)"
                    )
                    had_error = True

    # 2. Wayfire ABI pinning lockstep & src/api/ header fingerprint
    wf_pb = pkg_dir / "wayfire" / "PKGBUILD"
    if wf_pb.is_file():
        wf_text = wf_pb.read_text(encoding="utf-8")
        wf_provides = parse_pkgbuild_array(wf_text, "provides") or []
        wf_deps = parse_pkgbuild_array(wf_text, "depends") or []
        wf_sources = parse_pkgbuild_array(wf_text, "source") or []
        abi_entries = [p for p in wf_provides if p.startswith("wayfire-abi=")]
        if len(abi_entries) != 1:
            res.error(
                "packages/wayfire/PKGBUILD: must export exactly one provides=('wayfire-abi=<ver>') entry"
            )
            had_error = True
        else:
            abi_pin = abi_entries[0]
            abi_ver = abi_pin.split("=", 1)[1]
            if not re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", abi_ver):
                res.error(
                    f"packages/wayfire/PKGBUILD: '{abi_pin}' must use a hyphen-free numeric version (e.g. 0.11.0.1)"
                )
                had_error = True
            for plugin_pkg in ("pixdecor", "wayfire-plugins-extra", "kanso-media"):
                plugin_pb = pkg_dir / plugin_pkg / "PKGBUILD"
                if not plugin_pb.is_file():
                    continue
                _, plugin_deps = parse_pkgbuild_depends(plugin_pb)
                if abi_pin not in plugin_deps:
                    res.error(
                        f"packages/{plugin_pkg}/PKGBUILD: depends=() must pin exact '{abi_pin}' matching wayfire"
                    )
                    had_error = True
        if not any(d.startswith("wf-config<") for d in wf_deps):
            res.error(
                "packages/wayfire/PKGBUILD: depends=() must declare an upper bound on wf-config (e.g. 'wf-config<0.12.0')"
            )
            had_error = True

        actual_api_hash = compute_wayfire_api_fingerprint(wf_pb.parent, wf_sources)
        m_api_hash = re.search(r"(?m)^#\s*kanso-wayfire-api-sha256=([0-9a-f]{64})\s*$", wf_text)
        if not m_api_hash:
            res.error(
                "packages/wayfire/PKGBUILD: missing '# kanso-wayfire-api-sha256=<64-hex>' fingerprint comment "
                f"(current src/api/ hash: {actual_api_hash})"
            )
            had_error = True
        elif m_api_hash.group(1) != actual_api_hash:
            res.error(
                "packages/wayfire/PKGBUILD: Wayfire src/api/ patch fingerprint changed "
                f"(recorded {m_api_hash.group(1)[:16]}..., actual {actual_api_hash[:16]}...); "
                "bump provides=('wayfire-abi=...') across wayfire, pixdecor, wayfire-plugins-extra and kanso-media "
                f"and update '# kanso-wayfire-api-sha256={actual_api_hash}'"
            )
            had_error = True

    # 3. Cross-manifest validation: packages/ <-> archiso/packages.x86_64 <-> build-repo.sh <-> cleanup-live.sh
    iso_pkgs_path = REPO_ROOT / "archiso" / "packages.x86_64"
    if iso_pkgs_path.is_file():
        target_iso_pkgs, live_iso_pkgs = parse_packages_x86_64(iso_pkgs_path)
        for pb in pkgbuilds:
            dir_name = pb.parent.name
            text = pb.read_text(encoding="utf-8")
            if "# kanso:optional" in text:
                continue
            is_live_only = "# kanso:live-only" in text
            names = set(parse_pkgbuild_pkgnames(text, dir_name))
            if is_live_only:
                if not (names & live_iso_pkgs):
                    res.error(
                        f"packages/{dir_name}/PKGBUILD: live-only package missing from "
                        "archiso/packages.x86_64 live-only block"
                    )
                    had_error = True
            else:
                if not (names & target_iso_pkgs):
                    res.error(
                        f"packages/{dir_name}/PKGBUILD: target package missing from "
                        "archiso/packages.x86_64 (add it or mark '# kanso:optional')"
                    )
                    had_error = True

        cleanup_script = REPO_ROOT / "calamares" / "jobs" / "cleanup-live.sh"
        if cleanup_script.is_file():
            cleanup_text = cleanup_script.read_text(encoding="utf-8")
            cleanup_pkgs = set(parse_pkgbuild_array(cleanup_text, "MANDATORY_PKGS") or []) | set(
                parse_pkgbuild_array(cleanup_text, "OPTIONAL_LIVE_ONLY_PKGS") or []
            )
            for live_pkg in sorted(live_iso_pkgs):
                if live_pkg not in cleanup_pkgs:
                    res.error(
                        f"archiso/packages.x86_64: live-only package '{live_pkg}' is not listed in "
                        "calamares/jobs/cleanup-live.sh (MANDATORY_PKGS / OPTIONAL_LIVE_ONLY_PKGS)"
                    )
                    had_error = True

    build_repo_script = REPO_ROOT / "scripts" / "build-repo.sh"
    if build_repo_script.is_file():
        br_text = build_repo_script.read_text(encoding="utf-8")
        m_ordered = re.search(r"(?m)^\s*local\s+ordered_local=\(([^)]*)\)", br_text, flags=re.DOTALL)
        if m_ordered:
            body = re.sub(r"#[^\n]*", "", m_ordered.group(1))
            ordered_pkgs = [tok for tok in body.split() if tok]
            for pkg in ordered_pkgs:
                if pkg not in pkg_dirs:
                    res.error(
                        f"scripts/build-repo.sh: ordered_local lists '{pkg}' which has no packages/{pkg}/PKGBUILD"
                    )
                    had_error = True

    if not had_error:
        res.ok(
            f"package & manifest guards passed ({len(pkgbuilds)} PKGBUILDs, "
            f"{local_hashes_verified} local hashes verified, Wayfire ABI + API fingerprint, cross-manifest sync)"
        )


def check_deps(res: LintResult, _strict: bool) -> None:
    had_error = False

    # 1. Zero-AUR build/packaging invariant (all custom/third-party packages must be pinned local PKGBUILDs)
    legacy_aur_manifest = REPO_ROOT / "packages" / "aur-packages.txt"
    if legacy_aur_manifest.exists():
        res.error(
            "packages/aur-packages.txt must not exist (Kanso OS does not rely on the AUR; "
            "maintain pinned upstream PKGBUILDs under packages/)"
        )
        had_error = True

    for root_name in ("packages", "scripts", "archiso", "calamares"):
        base = REPO_ROOT / root_name
        for path in iter_repo_files(base):
            rel = path.relative_to(REPO_ROOT).as_posix()
            if rel == "scripts/lint.py" or rel.startswith("scripts/tests/"):
                continue
            if path.suffix.lower() in (".md", ".png", ".jpg", ".jpeg", ".webp", ".ico", ".svg", ".ttf", ".otf"):
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            if contains_aur_url(text):
                res.error(
                    f"{rel}: forbidden aur.archlinux.org reference in build/packaging pipeline "
                    "(Kanso OS must pull only from official Arch repos or pinned upstream sources)"
                )
                had_error = True

    # 2. packages/*/PKGBUILD
    pkg_dir = REPO_ROOT / "packages"
    for pkgbuild in sorted(pkg_dir.glob("*/PKGBUILD")):
        is_live_only, deps = parse_pkgbuild_depends(pkgbuild)
        rel = pkgbuild.relative_to(REPO_ROOT).as_posix()
        for dep in deps:
            if is_forbidden_pkg(dep):
                if is_live_only and re.split(r"[<>=:]", dep, maxsplit=1)[0] in LIVE_ONLY_ALLOWED:
                    continue
                res.error(f"{rel}: forbidden GNOME/KDE dependency in depends=(): '{dep}'")
                had_error = True

    # 3. archiso/packages.x86_64 (when created in Stage 3+)
    iso_pkgs = REPO_ROOT / "archiso" / "packages.x86_64"
    if iso_pkgs.is_file():
        in_live_block = False
        for lineno, raw in enumerate(iso_pkgs.read_text(encoding="utf-8").splitlines(), start=1):
            stripped = raw.strip()
            if stripped == "# kanso:live-only-begin":
                in_live_block = True
                continue
            if stripped == "# kanso:live-only-end":
                in_live_block = False
                continue
            if not stripped or stripped.startswith("#"):
                continue
            inline_live = "# live-only" in stripped
            pkg = stripped.split("#", 1)[0].strip()
            if is_forbidden_pkg(pkg):
                if (in_live_block or inline_live) and pkg in LIVE_ONLY_ALLOWED:
                    continue
                res.error(
                    f"archiso/packages.x86_64:{lineno}: forbidden GNOME/KDE package '{pkg}' outside live-only block"
                )
                had_error = True

    if not had_error:
        res.ok("dependency-bleed & zero-AUR guards clean (zero forbidden GNOME/KDE target deps, zero AUR pipeline refs)")


def check_balanced_braces(text: str) -> bool:
    cleaned = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    cleaned = re.sub(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'', "", cleaned)
    depth = 0
    for ch in cleaned:
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth < 0:
                return False
    return depth == 0


def check_configs(res: LintResult, strict: bool) -> None:
    yaml_mod = None
    try:
        import yaml  # type: ignore[import-not-found]

        yaml_mod = yaml
    except ImportError:
        yaml_mod = None

    checked = 0
    had_error = False
    yaml_skipped = 0

    for root_name in ("configs", "calamares"):
        base = REPO_ROOT / root_name
        for path in iter_repo_files(base):
            if path.name in ("README.md", ".gitkeep") or path.suffix.lower() in (".png", ".jpg", ".jpeg", ".webp", ".ico"):
                continue
            rel = path.relative_to(REPO_ROOT).as_posix()
            suffix = path.suffix.lower()
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError as exc:
                res.error(f"{rel}: not valid UTF-8: {exc}")
                had_error = True
                continue

            if suffix == ".json":
                checked += 1
                try:
                    json.loads(text)
                except json.JSONDecodeError as exc:
                    res.error(f"{rel}: invalid JSON: {exc}")
                    had_error = True
            elif suffix == ".toml":
                checked += 1
                try:
                    tomllib.loads(text)
                except tomllib.TOMLDecodeError as exc:
                    res.error(f"{rel}: invalid TOML: {exc}")
                    had_error = True
            elif suffix in (".service", ".path", ".target") or (
                suffix == ".conf" and "systemd" in path.parts and path.parent.name.endswith(".d")
            ):
                checked += 1
                parser = configparser.ConfigParser(interpolation=None, strict=False)
                try:
                    parser.read_string(text)
                except configparser.Error as exc:
                    res.error(f"{rel}: invalid systemd unit INI: {exc}")
                    had_error = True
                    continue
                if suffix == ".service":
                    if not parser.has_section("Unit") or not parser.has_section("Service"):
                        res.error(f"{rel}: systemd .service must define [Unit] and [Service] sections")
                        had_error = True
                    elif not parser.has_option("Service", "ExecStart"):
                        res.error(f"{rel}: systemd .service must define ExecStart= in [Service]")
                        had_error = True
                elif suffix == ".path":
                    if not parser.has_section("Unit") or not parser.has_section("Path"):
                        res.error(f"{rel}: systemd .path must define [Unit] and [Path] sections")
                        had_error = True
                elif suffix == ".target":
                    if not parser.has_section("Unit"):
                        res.error(f"{rel}: systemd .target must define a [Unit] section")
                        had_error = True
                elif not parser.sections():
                    res.error(f"{rel}: systemd drop-in must define at least one section")
                    had_error = True
            elif suffix == ".preset":
                checked += 1
                for lineno, raw_line in enumerate(text.splitlines(), start=1):
                    sline = raw_line.strip()
                    if not sline or sline.startswith("#"):
                        continue
                    if not re.match(r"^(enable|disable)\s+\S+", sline):
                        res.error(f"{rel}:{lineno}: invalid systemd preset directive: {sline}")
                        had_error = True
            elif (
                suffix in (".ini", ".kvconfig", ".override")
                or path.name in ("qt5ct.conf", "qt6ct.conf", "portals.conf")
                or (path.name == "config" and path.parent.name == "xdg-desktop-portal-wlr")
            ):
                checked += 1
                ini_text = text
                # foot allows top-level include=... directives before [section] headers
                if path.parent.name == "foot":
                    ini_text = "\n".join(
                        ln for ln in text.splitlines() if not re.match(r"^\s*include\s*=", ln)
                    )
                parser = configparser.ConfigParser(interpolation=None, strict=False)
                try:
                    parser.read_string(ini_text)
                except configparser.Error as exc:
                    res.error(f"{rel}: invalid INI: {exc}")
                    had_error = True
            elif (
                suffix == ".xml"
                or path.name == "fonts.conf"
                or (
                    suffix == ".conf"
                    and (
                        "fontconfig" in path.parts
                        or (path.parent.name == "conf.d" and path.parent.parent.name == "fonts")
                    )
                )
            ):
                checked += 1
                try:
                    ET.fromstring(text)
                except ET.ParseError as exc:
                    res.error(f"{rel}: invalid XML: {exc}")
                    had_error = True
            elif suffix in (".yaml", ".yml") or (root_name == "calamares" and suffix == ".conf"):
                checked += 1
                if yaml_mod is None:
                    yaml_skipped += 1
                else:
                    try:
                        yaml_mod.safe_load(text)
                    except Exception as exc:  # noqa: BLE001
                        res.error(f"{rel}: invalid YAML: {exc}")
                        had_error = True
            elif suffix in (".css", ".rasi"):
                checked += 1
                if not check_balanced_braces(text):
                    res.error(f"{rel}: unbalanced curly braces in stylesheet")
                    had_error = True
            elif path.name == "sfwbar.config":
                checked += 1
                if "#CSS" in text:
                    css_part = text.split("#CSS", 1)[1]
                    if not check_balanced_braces(css_part):
                        res.error(f"{rel}: unbalanced curly braces in #CSS section")
                        had_error = True

    if yaml_skipped:
        msg = f"PyYAML not installed; skipped {yaml_skipped} YAML/Calamares config file(s)"
        if strict:
            res.error(msg)
            had_error = True
        else:
            res.warn(msg)

    if not had_error:
        res.ok(f"config syntax validation passed ({checked} file(s) checked)")


def check_icons(res: LintResult, _strict: bool) -> None:
    """Enforce single-source-of-truth icon wrapper (configs/icons/theme.toml) & 100% *-symbolic coverage."""
    icons_dir = REPO_ROOT / "configs" / "icons"
    theme_toml = icons_dir / "theme.toml"
    if not theme_toml.is_file():
        res.error("configs/icons/theme.toml is missing")
        return

    had_error = False
    for obsolete in ("fluent-manifest.tsv", "fluent-svg", "LICENSE.fluent-ui-system-icons"):
        if (icons_dir / obsolete).exists():
            res.error(f"configs/icons/{obsolete}: obsolete Fluent icon overlay asset must be removed")
            had_error = True

    try:
        manifest = tomllib.loads(theme_toml.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as exc:
        res.error(f"configs/icons/theme.toml: invalid TOML: {exc}")
        return

    meta = manifest.get("meta")
    modes = manifest.get("modes")
    if not isinstance(meta, dict) or not isinstance(modes, dict):
        res.error("configs/icons/theme.toml: expected [meta] and [modes.{dark,light}] tables")
        return

    pkg_name = str(meta.get("package", "")).strip()
    symbolic_src = str(meta.get("symbolic_source_dir", "")).strip()
    aliases_file = str(meta.get("aliases_file", "")).strip()
    dark_cfg = modes.get("dark") if isinstance(modes.get("dark"), dict) else {}
    light_cfg = modes.get("light") if isinstance(modes.get("light"), dict) else {}
    dark_name = str(dark_cfg.get("name", "")).strip()
    light_name = str(light_cfg.get("name", "")).strip()

    if not pkg_name:
        res.error("configs/icons/theme.toml: [meta].package must be set")
        had_error = True
    if not symbolic_src or "/" in symbolic_src or ".." in symbolic_src:
        res.error(f"configs/icons/theme.toml: invalid [meta].symbolic_source_dir '{symbolic_src}'")
        had_error = True
    if not dark_name or not light_name:
        res.error("configs/icons/theme.toml: [modes.dark].name and [modes.light].name must be set")
        return
    for mode_key, mode_cfg in (("dark", dark_cfg), ("light", light_cfg)):
        inherits = mode_cfg.get("inherits")
        if not isinstance(inherits, list) or not inherits or not all(isinstance(x, str) and x.strip() for x in inherits):
            res.error(f"configs/icons/theme.toml: [modes.{mode_key}].inherits must be a non-empty list")
            had_error = True

    # 1. Verify kanso-desktop-config PKGBUILD depends on the backing icon package
    desktop_pkgbuild = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"
    if pkg_name and desktop_pkgbuild.is_file():
        pkg_text = desktop_pkgbuild.read_text(encoding="utf-8")
        if f"'{pkg_name}'" not in pkg_text and f'"{pkg_name}"' not in pkg_text:
            res.error(
                f"packages/kanso-desktop-config/PKGBUILD: missing dependency '{pkg_name}' "
                "required by configs/icons/theme.toml"
            )
            had_error = True

    # 2. Enforce single-source-of-truth wrapper theme names across every desktop config & app fallback
    expected_snippets: tuple[tuple[Path, str], ...] = (
        (REPO_ROOT / "configs" / "skel" / ".config" / "gtk-3.0" / "settings.ini", f"gtk-icon-theme-name={dark_name}"),
        (REPO_ROOT / "configs" / "skel" / ".config" / "gtk-4.0" / "settings.ini", f"gtk-icon-theme-name={dark_name}"),
        (REPO_ROOT / "configs" / "skel" / ".config" / "qt5ct" / "qt5ct.conf", f"icon_theme={dark_name}"),
        (REPO_ROOT / "configs" / "skel" / ".config" / "qt6ct" / "qt6ct.conf", f"icon_theme={dark_name}"),
        (REPO_ROOT / "configs" / "etc" / "greetd" / "kanso-regreet.toml", f'icon_theme_name = "{dark_name}"'),
        (REPO_ROOT / "configs" / "glib-2.0" / "schemas" / "50-kanso.gschema.override", f"icon-theme='{dark_name}'"),
        (
            REPO_ROOT / "apps" / "kanso-settings" / "crates" / "kanso-settings-core" / "src" / "acrylic.rs",
            f'ThemeMode::Dark => "{dark_name}"',
        ),
        (
            REPO_ROOT / "apps" / "kanso-settings" / "crates" / "kanso-settings-core" / "src" / "acrylic.rs",
            f'ThemeMode::Light => "{light_name}"',
        ),
        (REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle", "kanso-settings"),
        (REPO_ROOT / "packages" / "kanso-desktop-config" / "kanso-desktop-config.install", f"/usr/share/icons/{dark_name}"),
        (REPO_ROOT / "packages" / "kanso-desktop-config" / "kanso-desktop-config.install", f"/usr/share/icons/{light_name}"),
        (REPO_ROOT / "apps/kanso-ui/src/foundation.rs", f'"{dark_name}"'),
        (REPO_ROOT / "apps/kanso-ui/src/foundation.rs", f'"{light_name}"'),
    )
    for target_path, needle in expected_snippets:
        rel = target_path.relative_to(REPO_ROOT).as_posix()
        if not target_path.is_file():
            res.error(f"{rel}: missing file referenced by icon theme SSOT audit")
            had_error = True
        elif needle not in target_path.read_text(encoding="utf-8"):
            res.error(f"{rel}: expected icon theme reference '{needle}' (from configs/icons/theme.toml)")
            had_error = True

    # Guard against stale provider-prefixed wrapper names leaking back into apps/ or configs/
    stale_re = re.compile(r"\bKanso-(?:Fluent|Papirus)-(?:Dark|Light)\b")
    for base in (REPO_ROOT / "apps", REPO_ROOT / "configs", REPO_ROOT / "packages" / "kanso-desktop-config"):
        for path in iter_repo_files(base):
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            m = stale_re.search(text)
            if m:
                rel = path.relative_to(REPO_ROOT).as_posix()
                res.error(
                    f"{rel}: stale icon theme name '{m.group(0)}' detected; "
                    f"use stable wrapper names '{dark_name}' / '{light_name}' from configs/icons/theme.toml"
                )
                had_error = True

    # 3. Validate symbolic alias map
    alias_names: set[str] = set()
    seen_pairs: set[tuple[str, str]] = set()
    alias_targets: list[tuple[int, str, str, str]] = []
    if aliases_file:
        aliases_path = icons_dir / aliases_file
        if not aliases_path.is_file():
            res.error(f"configs/icons/{aliases_file}: missing aliases_file referenced by configs/icons/theme.toml")
            had_error = True
        else:
            for lineno, raw in enumerate(aliases_path.read_text(encoding="utf-8").splitlines(), start=1):
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                parts = line.split("\t")
                if len(parts) != 3:
                    res.error(f"configs/icons/{aliases_file}:{lineno}: expected 3 tab-separated columns")
                    had_error = True
                    continue
                cat, icon_name, target_rel = parts
                if not cat.startswith("symbolic/"):
                    res.error(
                        f"configs/icons/{aliases_file}:{lineno}: category must be under symbolic/ (got '{cat}')"
                    )
                    had_error = True
                if not target_rel.endswith(".svg") or target_rel.startswith("/") or ".." in Path(target_rel).parts:
                    res.error(f"configs/icons/{aliases_file}:{lineno}: invalid symbolic target '{target_rel}'")
                    had_error = True
                pair = (cat, icon_name)
                if pair in seen_pairs:
                    res.error(f"configs/icons/{aliases_file}:{lineno}: duplicate entry ({cat}, {icon_name})")
                    had_error = True
                seen_pairs.add(pair)
                alias_names.add(icon_name)
                alias_targets.append((lineno, cat, icon_name, target_rel))

    # 4. Scan apps/, configs/ (excluding configs/icons/), and packages/sfwbar/ for all quoted *-symbolic names
    sym_re = re.compile(r"""["']([a-z0-9][a-z0-9._-]*-symbolic)["']""")
    used_symbolic: dict[str, set[str]] = {}
    scan_roots = (REPO_ROOT / "apps", REPO_ROOT / "configs", REPO_ROOT / "packages" / "sfwbar")
    for base in scan_roots:
        for path in iter_repo_files(base):
            rel = path.relative_to(REPO_ROOT).as_posix()
            if rel.startswith("configs/icons/"):
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            for m in sym_re.finditer(text):
                used_symbolic.setdefault(m.group(1), set()).add(rel)

    backing_root = Path("/usr/share/icons") / symbolic_src if symbolic_src else None
    if backing_root is not None and backing_root.is_dir():
        for lineno, _cat, _icon_name, target_rel in alias_targets:
            target_path = backing_root / target_rel
            if not target_path.is_file():
                res.error(
                    f"configs/icons/{aliases_file}:{lineno}: target '{target_rel}' not found under {backing_root}"
                )
                had_error = True

        backing_symbolic: set[str] = set()
        for root, dirs, files in os.walk(backing_root, followlinks=True):
            dirs[:] = [d for d in dirs if "@2x" not in d and "up-to" not in d]
            if "symbolic" not in Path(root).parts:
                continue
            for fname in files:
                if fname.endswith(".svg"):
                    backing_symbolic.add(fname[:-4])

        covered = backing_symbolic | alias_names
        missing_symbolic = sorted(name for name in used_symbolic if name not in covered)
        for name in missing_symbolic:
            refs = ", ".join(sorted(used_symbolic[name])[:3])
            res.error(
                f"unmapped symbolic icon '{name}' (used in {refs}): "
                f"not in {pkg_name}; add an alias in configs/icons/{aliases_file or 'papirus-aliases.tsv'}"
            )
            had_error = True

        if not had_error:
            res.ok(
                f"systemic icon wrapper audit passed ({dark_name}/{light_name} -> {pkg_name}, "
                f"{len(alias_targets)} alias(es), {len(used_symbolic)}/{len(used_symbolic)} repo *-symbolic icons covered)"
            )
    elif not had_error:
        res.ok(
            f"systemic icon wrapper SSOT passed ({dark_name}/{light_name} -> {pkg_name}, "
            f"{len(alias_targets)} alias(es); {len(used_symbolic)} repo *-symbolic icons; "
            f"{backing_root} not installed on host)"
        )


SESSION_START = re.compile(
    r"\b(?:dbus-run-session|broadwayd|Xvfb|xvfb-run)\b"
    r"|\bdbus-daemon\b.*--session\b"
    r"""|\bWLR_BACKENDS\b[\s'":=]+headless\b"""
)


def unguarded_session_line(source: str) -> int | None:
    """Catch raw test sessions, including setting XDG_RUNTIME_DIR too late."""
    preamble = []
    for lineno, line in enumerate(source.splitlines(), 1):
        if line.lstrip().startswith("#"):
            continue
        for start in SESSION_START.finditer(line):
            if re.search(r"run-isolated-session\.py[^;&|]*--[^;&|]*$", line[:start.start()]):
                continue
            # A test can re-exec itself, or refuse to proceed outside the
            # wrapper when deliberately exercising a competing private bus.
            before = "\n".join(preamble)
            if "XDG_RUNTIME_DIR" in before and re.search(
                r"(?m)^\s*if\b.*\bKANSO_ISOLATED_SESSION\b.*\n"
                r"(?:[ \t]+.*\n){0,2}[ \t]+(?:exec .*run-isolated-session\.py|raise\b|exit\b)",
                before,
            ):
                return None
            return lineno
        preamble.append(line)
    return None


def check_scripts(res: LintResult, strict: bool) -> None:
    had_error = False

    # 1. LF line-ending enforcement across all Linux-bound text files
    crlf_files: list[str] = []
    for path in iter_repo_files(REPO_ROOT):
        if path.suffix.lower() in LF_REQUIRED_SUFFIXES or path.name in LF_REQUIRED_NAMES:
            raw = path.read_bytes()
            if b"\r\n" in raw:
                crlf_files.append(path.relative_to(REPO_ROOT).as_posix())
    if crlf_files:
        for rel in crlf_files:
            res.error(f"{rel}: CRLF line endings detected (must use LF for Arch Build VM compatibility)")
        had_error = True

    # 2. Discover extensionless scripts by shebang across configs/ & archiso/
    extensionless_py: list[Path] = []
    extensionless_sh: list[Path] = []
    script_dirs = (
        REPO_ROOT / "configs" / "bin",
        REPO_ROOT / "configs" / "lib",
        REPO_ROOT / "configs" / "etc" / "systemd" / "user-environment-generators",
        REPO_ROOT / "archiso" / "airootfs" / "usr" / "local" / "bin",
    )
    for sdir in script_dirs:
        if not sdir.is_dir():
            continue
        for entry in sorted(sdir.iterdir()):
            if not entry.is_file() or entry.suffix:
                continue
            raw = entry.read_bytes()
            if b"\r\n" in raw:
                res.error(f"{entry.relative_to(REPO_ROOT).as_posix()}: CRLF line endings detected (must use LF)")
                had_error = True
            first_line = raw.split(b"\n", 1)[0].decode("utf-8", "replace").strip()
            if "python" in first_line and first_line.startswith("#!"):
                extensionless_py.append(entry)
            elif "bash" in first_line and first_line.startswith("#!"):
                extensionless_sh.append(entry)

    # 3. Python in-memory syntax compile check (no __pycache__ pollution)
    py_files = [p for p in iter_repo_files(REPO_ROOT) if p.suffix == ".py"] + extensionless_py
    for py_path in py_files:
        try:
            source_text = py_path.read_text(encoding="utf-8")
            compile(source_text, str(py_path), "exec")
        except (SyntaxError, UnicodeDecodeError) as exc:
            res.error(f"{py_path.relative_to(REPO_ROOT).as_posix()}: Python syntax error: {exc}")
            had_error = True

    # 4. Bash strict header & shellcheck
    sh_files = [p for p in iter_repo_files(REPO_ROOT) if p.suffix == ".sh"] + extensionless_sh

    for test in py_files + sh_files:
        if test.is_relative_to(REPO_ROOT / "scripts" / "tests"):
            line = unguarded_session_line(test.read_text(encoding="utf-8", errors="replace"))
            if line is not None:
                res.error(f"{test.relative_to(REPO_ROOT).as_posix()}:{line}: start desktop tests "
                          "via scripts/run-isolated-session.py -- COMMAND before starting D-Bus or a display")
                had_error = True

    for sh_path in sh_files:
        rel = sh_path.relative_to(REPO_ROOT).as_posix()
        lines = sh_path.read_text(encoding="utf-8").splitlines()
        if rel.startswith("configs/etc/profile.d/"):
            continue
        if not lines or not lines[0].startswith("#!/usr/bin/env bash"):
            res.error(f"{rel}: bash script must start with '#!/usr/bin/env bash'")
            had_error = True
        if rel != "archiso/profiledef.sh" and "set -euo pipefail" not in lines[:20]:
            res.error(f"{rel}: bash script must enable 'set -euo pipefail' near top of file")
            had_error = True

    if sh_files:
        shellcheck = shutil.which("shellcheck")
        if shellcheck is None:
            msg = f"shellcheck not found on PATH; skipped linting {len(sh_files)} shell script(s)"
            if strict:
                res.error(msg)
                had_error = True
            else:
                res.warn(msg)
        else:
            proc = subprocess.run(
                [shellcheck, "-x", "-P", "SCRIPTDIR", *[str(p) for p in sh_files]],
                cwd=REPO_ROOT,
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode != 0:
                res.error(f"shellcheck failed:\n{proc.stdout}{proc.stderr}".rstrip())
                had_error = True

    if not had_error:
        res.ok(f"scripts & line-ending checks passed ({len(sh_files)} bash, {len(py_files)} python)")


def check_changes(res: LintResult, _strict: bool) -> None:
    changes_dir = REPO_ROOT / ".changes"
    if not changes_dir.is_dir():
        res.error(".changes/ directory is missing")
        return

    pattern = re.compile(r"^(feat|fix|perf|refactor|chore|security|docs)-[a-z0-9][a-z0-9-]*\.md$")
    fragments = [p for p in sorted(changes_dir.iterdir()) if p.is_file() and p.name not in ("README.md", ".gitkeep")]
    had_error = False

    for frag in fragments:
        if not pattern.fullmatch(frag.name):
            res.error(f".changes/{frag.name}: invalid fragment name (expected <type>-<slug>.md)")
            had_error = True
        if not frag.read_text(encoding="utf-8").strip():
            res.error(f".changes/{frag.name}: changelog fragment must not be empty")
            had_error = True

    if not had_error:
        res.ok(f".changes/ fragments valid ({len(fragments)} pending fragment(s))")


def check_tokens(res: LintResult, _strict: bool) -> None:
    """Verify skel tokens-{dark,light}.css match DEFAULT_MATERIAL_{DARK,LIGHT} and semantic roles."""
    acrylic_rs = REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs"
    tokens_dark = REPO_ROOT / "configs/skel/.config/kanso/tokens-dark.css"
    tokens_light = REPO_ROOT / "configs/skel/.config/kanso/tokens-light.css"

    if not acrylic_rs.is_file():
        res.error("Missing apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs")
        return

    src = acrylic_rs.read_text(encoding="utf-8")
    had_error = False

    def _extract_rust_float(block: str, field: str) -> float | None:
        m = re.search(rf"\b{re.escape(field)}:\s*([0-9]+(?:\.[0-9]+)?)", block)
        return float(m.group(1)) if m else None

    def _extract_css_alpha(text: str, token: str) -> float | None:
        m = re.search(
            rf"@define-color\s+{re.escape(token)}\s+rgba\([^,]+,[^,]+,[^,]+,\s*([0-9]+(?:\.[0-9]+)?)\s*\)",
            text,
        )
        return float(m.group(1)) if m else None

    def _derived_alphas(mode_name: str, a: float) -> tuple[float, float]:
        a_q = round(max(0.0, min(1.0, a)), 2)
        if a_q >= 0.995:
            return (1.0, 1.0)
        if a_q <= 0.005:
            return (0.0, 0.0)
        if mode_name == "dark":
            return (a_q, a_q)
        bar = round(a_q + 0.40 * a_q * (1.0 - a_q), 2)
        pop = round(a_q + 0.65 * a_q * (1.0 - a_q), 2)
        return (bar, pop)

    required_tokens = (
        "kanso_bg",
        "kanso_bg_elevated",
        "kanso_bg_popover",
        "kanso_bg_bar",
        "kanso_bg_recessed",
        "kanso_border",
        "kanso_border_hi",
        "kanso_outline",
        "kanso_shell_outline",
        "kanso_top_bevel",
        "kanso_top_bevel_inactive",
        "kanso_control_bg",
        "kanso_hover",
        "kanso_pressed",
        "kanso_subtle_hover",
        "kanso_subtle_border",
        "kanso_control_edge",
        "kanso_focus_ring",
        "kanso_bar_indicator",
        "kanso_tab_selected",
        "kanso_tab_selected_inactive",
        "kanso_shadow",
        "kanso_active",
        "kanso_accent",
        "kanso_accent_fg",
        "kanso_accent_text",
        "kanso_accent_subtle",
        "kanso_accent_hover",
        "kanso_accent_edge",
        "kanso_fg",
        "kanso_fg_muted",
        "kanso_fg_disabled",
        "kanso_urgent",
        "kanso_urgent_subtle",
        "kanso_urgent_hover",
        "kanso_urgent_edge",
        "kanso_close_hover",
        "kanso_close_pressed",
        "kanso_close_fg",
    )

    consts = {
        "dark": (
            re.search(
                r"pub const DEFAULT_MATERIAL_DARK:\s*AcrylicMaterial\s*=\s*AcrylicMaterial\s*\{(.*?)\};",
                src,
                re.DOTALL,
            ),
            tokens_dark,
        ),
        "light": (
            re.search(
                r"pub const DEFAULT_MATERIAL_LIGHT:\s*AcrylicMaterial\s*=\s*AcrylicMaterial\s*\{(.*?)\};",
                src,
                re.DOTALL,
            ),
            tokens_light,
        ),
    }

    for mode_name, (m_const, css_path) in consts.items():
        if not m_const:
            res.error(f"Could not parse DEFAULT_MATERIAL_{mode_name.upper()} in acrylic.rs")
            had_error = True
            continue
        if not css_path.is_file():
            res.error(f"Missing {css_path.relative_to(REPO_ROOT)}")
            had_error = True
            continue

        const_body = m_const.group(1)
        css_text = css_path.read_text(encoding="utf-8")
        rel_css = css_path.relative_to(REPO_ROOT)

        surface = _extract_rust_float(const_body, "surface_opacity")
        inner = _extract_rust_float(const_body, "inner_surface_opacity")
        if surface is None or inner is None:
            res.error(f"Could not extract material opacity defaults for {mode_name} in acrylic.rs")
            had_error = True
            continue

        exp_bar, exp_pop = _derived_alphas(mode_name, surface)
        for css_token, expected in (
            ("kanso_bg", surface),
            ("kanso_bg_elevated", inner),
            ("kanso_bg_bar", exp_bar),
            ("kanso_bg_popover", exp_pop),
        ):
            c_val = _extract_css_alpha(css_text, css_token)
            if c_val is None:
                res.error(f"{rel_css}: missing or non-rgba @{css_token}")
                had_error = True
            elif abs(expected - c_val) > 1e-4:
                res.error(
                    f"{rel_css}: @{css_token} alpha ({c_val:.2f}) does not match "
                    f"acrylic.rs {mode_name} default ({expected:.2f})"
                )
                had_error = True

        for tok in required_tokens:
            if not re.search(rf"^\s*@define-color\s+{re.escape(tok)}\b", css_text, re.MULTILINE):
                res.error(f"{rel_css}: missing required semantic token @{tok}")
                had_error = True

    if not had_error:
        res.ok("Acrylic token defaults and semantic roles in sync (tokens-{dark,light}.css == acrylic.rs)")


def parse_css_rules(text: str) -> dict[str, dict[str, str]]:
    """Parse top-level CSS selector blocks into {selector -> {prop: value}}."""
    cleaned = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    rules: dict[str, dict[str, str]] = {}
    for m in re.finditer(r"([^{};]+)\{([^{}]*)\}", cleaned):
        selectors = [re.sub(r"\s+", " ", s.strip()) for s in m.group(1).split(",") if s.strip()]
        decls: dict[str, str] = {}
        for item in m.group(2).split(";"):
            if ":" not in item:
                continue
            prop, val = item.split(":", 1)
            p = prop.strip().lower()
            v = re.sub(r"\s+", " ", val.strip())
            if p and v:
                decls[p] = v
        for sel in selectors:
            rules.setdefault(sel, {}).update(decls)
    return rules


def check_embedded_css(res: LintResult, source: Path, constant: str, canonical: Path) -> bool:
    text = source.read_text(encoding="utf-8") if source.is_file() else ""
    match = re.search(rf'const\s+{constant}\s*:\s*&str\s*=\s*include_str!\("([^"]+)"\);', text)
    if not match or (source.parent / match[1]).resolve() != canonical.resolve():
        res.error(f"{source.relative_to(REPO_ROOT)}: {constant} must embed {canonical.relative_to(REPO_ROOT)}")
        return False
    return True


def check_typography(res: LintResult, _strict: bool) -> None:
    """Enforce single-source-of-truth Kanso typography scale across GTK, Wayfire, and apps."""
    typo_path = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "typography.css"
    if not typo_path.is_file():
        res.error("configs/skel/.config/kanso/typography.css is missing")
        return

    had_error = False
    typo_text = typo_path.read_text(encoding="utf-8")
    if not check_balanced_braces(typo_text):
        res.error("configs/skel/.config/kanso/typography.css: unbalanced curly braces")
        return

    canonical_rules = parse_css_rules(typo_text)

    # 1. Verify required Kanso roles declare explicit rem font-size + font-weight
    required_sized_roles = (
        ".kanso-large-title",
        ".kanso-title-1",
        ".kanso-page-title",
        ".kanso-title-2",
        ".kanso-title-3",
        ".kanso-title-4",
        ".kanso-window-title",
        ".kanso-subtitle",
        ".kanso-heading",
        ".kanso-subheading",
        ".kanso-body-lg",
        ".kanso-body",
        ".kanso-body-medium",
        ".kanso-body-strong",
        ".kanso-caption-heading",
        ".kanso-caption-strong",
        ".kanso-caption",
        ".kanso-micro-heading",
        ".kanso-micro-strong",
        ".kanso-micro-medium",
        ".kanso-micro",
        ".kanso-overline",
    )
    for role in required_sized_roles:
        decls = canonical_rules.get(role)
        if not decls:
            res.error(f"typography.css: missing required canonical role '{role}'")
            had_error = True
            continue
        sz = decls.get("font-size", "")
        wt = decls.get("font-weight", "")
        if not re.fullmatch(r"[0-9]+(?:\.[0-9]+)?rem", sz):
            res.error(f"typography.css: role '{role}' must set font-size in rem, got '{sz}'")
            had_error = True
        if not re.fullmatch(r"[1-9]00", wt):
            res.error(f"typography.css: role '{role}' must set explicit numeric font-weight, got '{wt}'")
            had_error = True

    if canonical_rules.get(".kanso-monospace", {}).get("font-family") != "monospace":
        res.error("typography.css: .kanso-monospace must declare font-family: monospace")
        had_error = True

    # 2. Verify GTK/Adwaita aliases & window header titles stay bound to canonical Kanso roles
    expected_aliases = (
        (".large-title", ".kanso-large-title"),
        (".title-1", ".kanso-title-1"),
        (".title-2", ".kanso-title-2"),
        (".title-3", ".kanso-title-3"),
        (".title-4", ".kanso-title-4"),
        ("headerbar .title", ".kanso-window-title"),
        (".titlebar .title", ".kanso-window-title"),
        ("windowtitle > .title", ".kanso-window-title"),
        (".heading", ".kanso-heading"),
        (".body", ".kanso-body-lg"),
        (".caption-heading", ".kanso-caption-heading"),
        (".caption", ".kanso-caption"),
        (".monospace", ".kanso-monospace"),
    )
    for alias, target in expected_aliases:
        if canonical_rules.get(alias) != canonical_rules.get(target):
            res.error(
                f"typography.css: GTK alias '{alias}' ({canonical_rules.get(alias)}) "
                f"does not match canonical role '{target}' ({canonical_rules.get(target)})"
            )
            had_error = True

    # 3. Verify GTK3 & GTK4 live-theme overlays import typography.css and don't duplicate header/title rules,
    #    and verify user ~/.config/gtk-{3.0,4.0}/gtk.css do NOT freeze tokens.css at PRIORITY_USER.
    for gtk_rel in ("configs/skel/.config/kanso/gtk-3.0.css", "configs/skel/.config/kanso/gtk-4.0.css"):
        gtk_path = REPO_ROOT / gtk_rel
        if not gtk_path.is_file():
            res.error(f"Missing {gtk_rel}")
            had_error = True
            continue
        gtk_text = gtk_path.read_text(encoding="utf-8")
        if '@import url("typography.css");' not in gtk_text:
            res.error(f"{gtk_rel}: must import typography.css")
            had_error = True
        gtk_rules = parse_css_rules(gtk_text)
        for forbidden_dup in (".title-4", "headerbar .title", ".titlebar .title", "windowtitle > .title"):
            if forbidden_dup in gtk_rules:
                res.error(
                    f"{gtk_rel}: duplicates '{forbidden_dup}' locally (must come solely from typography.css)"
                )
                had_error = True

    for user_gtk_rel in ("configs/skel/.config/gtk-3.0/gtk.css", "configs/skel/.config/gtk-4.0/gtk.css"):
        user_gtk_path = REPO_ROOT / user_gtk_rel
        if user_gtk_path.is_file():
            cleaned_user_css = re.sub(
                r"/\*.*?\*/", "", user_gtk_path.read_text(encoding="utf-8"), flags=re.DOTALL
            )
            if "tokens.css" in cleaned_user_css or "@define-color" in cleaned_user_css:
                res.error(
                    f"{user_gtk_rel}: must not import tokens.css or define theme colors "
                    "(GTK loads user gtk.css once at startup and never reloads it)"
                )
                had_error = True

    # 4. Include standalone stylesheets such as kanso-ui's shared component styles.
    fixed_size_re = re.compile(r"font-size\s*:\s*[0-9]+(?:\.[0-9]+)?\s*(?:pt|px)\b", re.IGNORECASE)
    css_scan_paths = [
        typo_path,
        REPO_ROOT / "configs/skel/.config/kanso/gtk-3.0.css",
        REPO_ROOT / "configs/skel/.config/kanso/gtk-4.0.css",
        REPO_ROOT / "configs/skel/.config/gtk-3.0/gtk.css",
        REPO_ROOT / "configs/skel/.config/gtk-4.0/gtk.css",
        *sorted((REPO_ROOT / "apps").glob("*/crates/*-ui/src/style.rs")),
        *sorted((REPO_ROOT / "apps").glob("*/crates/*-ui/src/**/*.css")),
        *sorted((REPO_ROOT / "apps/kanso-ui/src").rglob("*.css")),
    ]
    for path in css_scan_paths:
        if not path.is_file():
            continue
        cleaned = re.sub(r"/\*.*?\*/", "", path.read_text(encoding="utf-8"), flags=re.DOTALL)
        for m in fixed_size_re.finditer(cleaned):
            rel = path.relative_to(REPO_ROOT).as_posix()
            res.error(f"{rel}: fixed font-size '{m.group(0)}' detected (use rem or typography.css class)")
            had_error = True

    # Both UI and headless Settings must embed the exact canonical file.
    fallback_sources = (
        (REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/typography.rs", "FALLBACK_TYPOGRAPHY_CSS"),
        (REPO_ROOT / "apps/kanso-ui/src/foundation.rs", "FALLBACK_TYPOGRAPHY"),
    )
    for source, constant in fallback_sources:
        if not check_embedded_css(res, source, constant, typo_path):
            had_error = True

    # 6. Verify DEFAULT_TITLE_4_SCALE / DEFAULT_WINDOW_TITLE_SCALE in kanso-settings
    #    and wayfire.ini pixdecor title_font match typography.css
    typo_rs = REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/typography.rs"
    typo_rs_text = typo_rs.read_text(encoding="utf-8") if typo_rs.is_file() else ""

    title4_sz = canonical_rules.get(".kanso-title-4", {}).get("font-size", "")
    m_t4 = re.fullmatch(r"([0-9]+(?:\.[0-9]+)?)rem", title4_sz)
    if m_t4 and typo_rs_text:
        t4_scale = float(m_t4.group(1))
        m_def = re.search(
            r"pub const DEFAULT_TITLE_4_SCALE:\s*f64\s*=\s*([0-9]+(?:\.[0-9]+)?);",
            typo_rs_text,
        )
        if not m_def or abs(float(m_def.group(1)) - t4_scale) > 1e-6:
            res.error(
                f"typography.rs DEFAULT_TITLE_4_SCALE does not match .kanso-title-4 ({t4_scale}rem)"
            )
            had_error = True

    wt_sz = canonical_rules.get(".kanso-window-title", {}).get("font-size", "")
    m_wt = re.fullmatch(r"([0-9]+(?:\.[0-9]+)?)rem", wt_sz)
    if m_wt:
        wt_scale = float(m_wt.group(1))
        if typo_rs_text:
            m_wt_def = re.search(
                r"pub const DEFAULT_WINDOW_TITLE_SCALE:\s*f64\s*=\s*([0-9]+(?:\.[0-9]+)?);",
                typo_rs_text,
            )
            if not m_wt_def or abs(float(m_wt_def.group(1)) - wt_scale) > 1e-6:
                res.error(
                    f"typography.rs DEFAULT_WINDOW_TITLE_SCALE does not match .kanso-window-title ({wt_scale}rem)"
                )
                had_error = True

        gtk_ini = REPO_ROOT / "configs/skel/.config/gtk-3.0/settings.ini"
        wf_ini = REPO_ROOT / "configs/skel/.config/wayfire.ini"
        if gtk_ini.is_file() and wf_ini.is_file():
            wf_text = wf_ini.read_text(encoding="utf-8")
            m_ui = re.search(r"(?m)^gtk-font-name\s*=\s*.*\s+([0-9]+(?:\.[0-9]+)?)\s*$", gtk_ini.read_text(encoding="utf-8"))
            m_wf = re.search(r"(?m)^title_font\s*=\s*.*\s+Bold\s+([0-9]+)\s*$", wf_text)
            if m_ui and m_wf:
                expected_pt = max(1, round(float(m_ui.group(1)) * wt_scale))
                actual_pt = int(m_wf.group(1))
                if actual_pt != expected_pt:
                    res.error(
                        f"wayfire.ini pixdecor title_font ({actual_pt}pt) does not match "
                        f"gtk-font-name ({m_ui.group(1)}pt) * .kanso-window-title ({wt_scale}rem) = {expected_pt}pt"
                    )
                    had_error = True

            wt_opacity_str = canonical_rules.get(".kanso-window-title", {}).get("opacity", "")
            m_fg_txt = re.search(
                r"(?m)^fg_text_color\s*=\s*[0-9.]+\s+[0-9.]+\s+[0-9.]+\s+([0-9]+(?:\.[0-9]+)?)\s*$",
                wf_text,
            )
            if wt_opacity_str and m_fg_txt:
                try:
                    wt_op = float(wt_opacity_str)
                    wf_op = float(m_fg_txt.group(1))
                    if abs(wt_op - wf_op) > 1e-3:
                        res.error(
                            f"wayfire.ini pixdecor fg_text_color alpha ({wf_op}) does not match "
                            f".kanso-window-title opacity ({wt_op})"
                        )
                        had_error = True
                except ValueError:
                    res.error(f"Invalid opacity on .kanso-window-title: '{wt_opacity_str}'")
                    had_error = True

    # 7. Ensure Kanso UI code uses .kanso-* typography classes instead of raw GTK/Adwaita names
    legacy_class_re = re.compile(
        r'\.add_class\(\s*"(large-title|title-[1-4]|heading|body|caption-heading|caption|monospace)"\s*\)'
    )
    for rs_path in sorted((REPO_ROOT / "apps").glob("*/crates/*-ui/src/**/*.rs")) + sorted((REPO_ROOT / "apps/kanso-ui/src").rglob("*.rs")):
        text = rs_path.read_text(encoding="utf-8")
        for m in legacy_class_re.finditer(text):
            rel = rs_path.relative_to(REPO_ROOT).as_posix()
            res.error(
                f"{rel}: uses raw GTK typography class '{m.group(1)}' instead of '.kanso-{m.group(1)}'"
            )
            had_error = True

    if not had_error:
        res.ok(
            f"typography single source of truth verified ({len(required_sized_roles) + 1} Kanso roles, "
            f"{len(expected_aliases)} GTK aliases, {len(fallback_sources)} synced app fallbacks)"
        )


def check_extruded(res: LintResult, strict: bool) -> None:
    """Validate Kanso OS single-source-of-truth Extruded Surface system (extruded.css)."""
    extruded_path = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "extruded.css"
    if not extruded_path.is_file():
        res.error("configs/skel/.config/kanso/extruded.css is missing")
        return

    extruded_text = extruded_path.read_text(encoding="utf-8")
    if extruded_text.count("{") != extruded_text.count("}"):
        res.error("configs/skel/.config/kanso/extruded.css: unbalanced curly braces")
        return

    canonical_rules = parse_css_rules(extruded_text)
    had_error = False

    required_selectors = (
        ".kanso-extruded",
        ".kanso-extruded.seam-bottom",
        ".kanso-extruded.seam-top",
        ".kanso-extruded.seam-left",
        ".kanso-extruded.seam-right",
        ".kanso-extruded.floating",
        ".kanso-extruded-bevel",
        "window.kanso-extruded-shell",
    )
    for sel in required_selectors:
        if sel not in canonical_rules:
            res.error(f"extruded.css: missing required canonical selector '{sel}'")
            had_error = True

    # Verify GTK3 & GTK4 live-theme overlays import extruded.css
    for gtk_rel in ("configs/skel/.config/kanso/gtk-3.0.css", "configs/skel/.config/kanso/gtk-4.0.css"):
        gtk_path = REPO_ROOT / gtk_rel
        if not gtk_path.is_file():
            res.error(f"Missing {gtk_rel}")
            had_error = True
            continue
        gtk_text = gtk_path.read_text(encoding="utf-8")
        if '@import url("extruded.css");' not in gtk_text:
            res.error(f"{gtk_rel}: must import extruded.css")
            had_error = True

    # Ensure sfwbar.config does not re-introduce legacy .bar-docked shell duplicates
    sfwbar_cfg = REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config"
    if sfwbar_cfg.is_file():
        sfwbar_text = sfwbar_cfg.read_text(encoding="utf-8")
        if ".bar-docked" in sfwbar_text:
            res.error(
                "configs/skel/.config/sfwbar/sfwbar.config: legacy '.bar-docked' rule detected "
                "(use system-wide .kanso-extruded from extruded.css)"
            )
            had_error = True

    if not check_embedded_css(res, REPO_ROOT / "apps/kanso-ui/src/foundation.rs", "FALLBACK_EXTRUDED", extruded_path):
        had_error = True

    if not had_error:
        res.ok(
            f"extruded surface single source of truth verified ({len(required_selectors)} core selectors, "
            f"canonical embedded fallback)"
        )


def default_menu_violations(root: Path):
    """Keep GTK Snug (C), Thunar Quick bar (F) and taskbar Default (A) aligned with Studio."""
    config = root / "configs/skel/.config"
    studio = root / "apps/kanso-studio/crates/kanso-studio-ui/src/studio.css"
    bar = config / "sfwbar/sfwbar.config"
    gtk = "menu:not(.ku-popup):not(.ku-actions):not(.float-sample):not(.kanso-extruded)"
    row = {"min-width": "40px", "min-height": "26px", "padding": "4px 10px",
           "margin": "1px 0", "border-radius": "8px"}
    snug = {"min-height": "20px", "padding": "3px 8px", "margin": "0", "border-radius": "6px"}
    quick = {"min-width": "30px", "min-height": "30px", "padding": "0", "margin": "0"}
    gtk3 = config / "kanso/gtk-3.0.css"
    gtk4 = config / "kanso/gtk-4.0.css"
    for path, menus in (
        (gtk3, (gtk,)),
        (gtk4, ("popover.menu",)),
        (studio, ("menu.studio-menu-popup", ".studio-menu-card")),
        (bar, ("menu", "menu#taskbar_menu", "menu.kanso-extruded")),
    ):
        rel = path.relative_to(root)
        if not path.is_file():
            yield f"{rel}: missing command menu stylesheet"
            continue
        css = path.read_text(encoding="utf-8")
        if path == bar:
            css = css.partition("#CSS")[2]
        rules = parse_css_rules(css)
        checks = []
        for menu in menus:
            card = menu == ".studio-menu-card"
            item = "button.ku-button.studio-menu-item" if card else "menuitem"
            sep = "separator.studio-menu-sep" if card else "separator"
            if path in (bar, studio):
                checks.extend([
                    (menu, {"padding": "6px"}),
                    (f"{menu} {item}", row),
                    (f"{menu} {sep}", {"min-height": "1px", "margin": "4px 8px"}),
                ])
            if path == gtk3:
                quiet_off = {
                    "background-color": "transparent",
                    "border-color": "transparent",
                    "color": "transparent",
                }
                quiet_on = {
                    "background-color": "transparent",
                    "border-color": "transparent",
                    "color": "@kanso_accent_text",
                }
                checks.extend([
                    (menu, {"padding": "4px"}),
                    (f"{menu} menuitem", {**snug, "min-width": "40px"}),
                    (f"{menu} separator", {"min-height": "1px", "margin": "3px 6px"}),
                    (f"{menu} menuitem.kanso-menu-quick-item", quick),
                    (f"{menu} menuitem check", quiet_off),
                    (f"{menu} menuitem radio", quiet_off),
                    (f"{menu} menuitem check:checked", quiet_on),
                    (f"{menu} menuitem radio:checked", quiet_on),
                ])
            if path == gtk4:
                quiet_off = {
                    "background-color": "transparent",
                    "border-color": "transparent",
                    "color": "transparent",
                }
                quiet_on = {
                    "background-color": "transparent",
                    "border-color": "transparent",
                    "color": "@kanso_accent_text",
                }
                checks.extend([
                    (f"{menu} > contents", {"padding": "4px"}),
                    (f"{menu} modelbutton", snug),
                    (f"{menu} separator", {"min-height": "1px", "margin": "3px 6px"}),
                    (f"{menu} check", quiet_off),
                    (f"{menu} radio", quiet_off),
                    (f"{menu} check:checked", quiet_on),
                    (f"{menu} radio:checked", quiet_on),
                ])
            if path == studio:
                for variant in ("menu-snug", "menu-quickbar"):
                    checks.extend([
                        (f"{menu}.{variant}", {"padding": "4px"}),
                        (f"{menu}.{variant} {item}", snug),
                        (f"{menu}.{variant} {sep}", {"margin": "3px 6px"}),
                    ])
                icon = "button.ku-button.studio-menu-quick-btn" if card else "menuitem.studio-menu-quick-item"
                checks.append((f"{menu} {icon}", quick))
        for selector, expected in checks:
            for prop, value in expected.items():
                if rules.get(selector, {}).get(prop) != value:
                    yield f"{rel}: command menus require {selector} {{ {prop}: {value}; }}"
        if path != bar:
            continue
        shared_rows = {f"{menu} menuitem" for menu in menus}
        for selector, props in rules.items():
            # Only the workspace diagram occupies a custom canvas inside its menu.
            if re.fullmatch(r"menu\.workspace-menu menuitem#workspace_canvas_item(:hover|:selected)?", selector):
                continue
            if not re.search(r"\bmenuitem(?:[.#:][^ ]*)?$", selector):
                continue
            overrides = any(p.startswith(("padding-", "margin-")) for p in props)
            if overrides or (selector not in shared_rows and row.keys() & props.keys()):
                yield f"{rel}: {selector} overrides Default (A) command spacing"


def taskbar_flyout_violations(root: Path):
    """New sfwbar panels inherit one trigger, layer role and animator."""
    package = root / "packages/sfwbar"
    controller = package / "taskbar-flyout.patch"
    if not controller.is_file():
        yield f"{controller.name}: missing shared taskbar flyout controller"
    # Existing specialized surfaces own their layer windows. Limit the
    # allowance to their current counts so another panel cannot slip in.
    standalone = {
        "bar-menu-drag-resize.patch": 1,
        "bar-tooltips.patch": 1,
        "taskbar-overflow.patch": 2,
        "volume-scroll-osd.patch": 1,
        "window-previews.patch": 1,
        controller.name: 2,  # panel and input backdrop
    }
    for path in sorted(package.glob("*.patch")):
        source = "\n".join(line[1:] for line in path.read_text(encoding="utf-8").splitlines()
                           if line.startswith("+") and not line.startswith("+++"))
        if len(re.findall(r"\bgtk_layer_init_for_window\s*\(", source)) > standalone.get(path.name, 0):
            yield f"{path.name}: use bar_flyout_new and bar_flyout_bind for new taskbar panels"
        if path == controller:
            for token in ('"kanso-extruded-flyout"', 'bar_flyout_capture(target, button)',
                          '"clicked", G_CALLBACK(toggle)', 'kanso_extrude_anim_open(',
                          'kanso_extrude_anim_close(', '"gtk-enable-animations"'):
                if token not in source:
                    yield f"{path.name}: shared taskbar behavior is missing {token}"
        elif re.search(r"\bbar_flyout_(?:new|bind)\s*\(", source):
            if not re.search(r"\bbar_flyout_bind\s*\(", source):
                yield f"{path.name}: bind the trigger through bar_flyout_bind"
            # Inner controls (e.g. Play/Pause) have their own clicked signals.
            # Only guard the trigger in the function that binds it.
            for block in re.split(r"(?m)^}", source):
                for trigger in re.findall(r"bar_flyout_bind\s*\([^,]+,\s*(\w+)\s*\)", block):
                    handler = (rf'g_signal_connect(?:_after|_swapped)?\s*\(\s*{trigger}\s*,'
                               r'\s*"(clicked|button-release-event)"')
                    if re.search(handler, block):
                        yield f"{path.name}: bar_flyout_bind already owns clicks on {trigger}"

    config = configparser.ConfigParser(interpolation=None, strict=False)
    config.read(root / "configs/skel/.config/wayfire.ini", encoding="utf-8")
    fade = config.get("animate", "fade_enabled_for", fallback="")
    if '!(app_id is "kanso-extruded-flyout")' not in fade:
        yield "wayfire.ini: exclude taskbar flyouts from compositor fades"


def check_ui(res: LintResult, _strict: bool) -> None:
    from ui_policy import violations

    items = list(violations(REPO_ROOT)) + list(default_menu_violations(REPO_ROOT))
    items.extend(taskbar_flyout_violations(REPO_ROOT))
    for item in items:
        res.error(item)
    if not items:
        res.ok("Shared GTK foundation, A/C/F menus, taskbar flyouts, components and exceptions verified")


def check_wayfire_ipc(res: LintResult, _strict: bool) -> None:
    """Keep the raw watch method in one crate. Recovery is tested at runtime."""
    from ui_policy import production

    apps = REPO_ROOT / "apps"
    client = apps / "kanso-wayfire-ipc"
    watch = "window-rules/events/watch"
    had_error = False
    for path in iter_repo_files(apps):
        if path.suffix != ".rs" or path.is_relative_to(client):
            continue
        text = path.read_text(encoding="utf-8")
        if watch in text and watch in production(text):
            res.error(f"{path.relative_to(REPO_ROOT)}: subscribe through kanso-wayfire-ipc "
                      f"instead of calling {watch} directly")
            had_error = True
    if not had_error:
        res.ok("Rust Wayfire event subscriptions use the shared client")


CHECKS = {
    "ui": check_ui,
    "wayfire-ipc": check_wayfire_ipc,
    "snapshot": check_snapshot,
    "deps": check_deps,
    "packages": check_packages,
    "configs": check_configs,
    "tokens": check_tokens,
    "typography": check_typography,
    "extruded": check_extruded,
    "icons": check_icons,
    "scripts": check_scripts,
    "changes": check_changes,
}


def main() -> int:
    parser = argparse.ArgumentParser(description="Kanso OS Tier 1 static linter & invariant guard")
    parser.add_argument("--strict", action="store_true", help="Fail if optional lint tools (shellcheck/PyYAML) are missing")
    parser.add_argument("--only", choices=tuple(CHECKS.keys()), help="Run only a single check category")
    args = parser.parse_args()

    res = LintResult()
    targets = [args.only] if args.only else list(CHECKS.keys())
    for name in targets:
        CHECKS[name](res, args.strict)

    if res.errors:
        print(f"\nTier 1 lint FAILED ({len(res.errors)} error(s), {len(res.warnings)} warning(s)).", file=sys.stderr)
        return 1

    print(f"\nTier 1 lint PASSED ({len(res.passes)} check(s) passed, {len(res.warnings)} warning(s)).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
