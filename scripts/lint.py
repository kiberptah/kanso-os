#!/usr/bin/env python3
"""Kanso OS — Non-interactive Tier 1 static linter & architecture invariant guard.

Checks:
  1. snapshot : Validates snapshot.env schema and pinned ALA date (YYYY/MM/DD).
  2. deps     : Enforces zero GNOME/KDE dependency bleed across target packages.
  3. configs  : Validates INI, YAML, TOML, JSON, and CSS/rasi syntax under configs/ & calamares/.
  4. icons    : Audits systemic Fluent monochrome icon manifest & 100% *-symbolic coverage across apps/configs.
  5. scripts  : Verifies LF line endings, Bash strict headers, shellcheck, and Python syntax.
  6. changes  : Validates .changes/ changelog fragment naming and non-empty content.
"""

from __future__ import annotations

import argparse
import configparser
import datetime as dt
import json
import os
import py_compile
import re
import shutil
import subprocess
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# Canonical forbidden target dependency patterns (must stay synced with AGENTS.md & check-pkg-deps.sh)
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
        r"^kcoreaddons($|-)",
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

LIVE_ONLY_ALLOWED = {"calamares", "kpmcore", "kcoreaddons"}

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


def is_forbidden_pkg(pkg: str) -> bool:
    name = re.split(r"[<>=:]", pkg.strip(), maxsplit=1)[0]
    if not name:
        return False
    return any(pat.match(name) for pat in FORBIDDEN_PATTERNS)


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


def parse_pkgbuild_depends(pkgbuild_path: Path) -> tuple[bool, list[str]]:
    text = pkgbuild_path.read_text(encoding="utf-8")
    is_live_only = "# kanso:live-only" in text
    deps: list[str] = []
    for match in re.finditer(r"(?m)^\s*depends\s*=\s*\(([^)]*)\)", text, flags=re.DOTALL):
        body = re.sub(r"#[^\n]*", "", match.group(1))
        for token in re.findall(r"""'([^']+)'|"([^"]+)"|([^\s'"]+)""", body):
            val = next(x for x in token if x)
            deps.append(val)
    return is_live_only, deps


def check_deps(res: LintResult, _strict: bool) -> None:
    had_error = False

    # 1. packages/aur-packages.txt
    aur_manifest = REPO_ROOT / "packages" / "aur-packages.txt"
    if not aur_manifest.is_file():
        res.error("packages/aur-packages.txt is missing")
        return

    for lineno, raw in enumerate(aur_manifest.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = re.fullmatch(r"(target|live-only):([a-z0-9@._+-]+)", line)
        if not m:
            res.error(f"packages/aur-packages.txt:{lineno}: invalid entry '{line}' (expected target:<pkg> or live-only:<pkg>)")
            had_error = True
            continue
        scope, pkg = m.group(1), m.group(2)
        if scope == "target" and is_forbidden_pkg(pkg):
            res.error(f"packages/aur-packages.txt:{lineno}: forbidden GNOME/KDE dependency in target scope: '{pkg}'")
            had_error = True
        elif scope == "live-only" and is_forbidden_pkg(pkg) and pkg not in LIVE_ONLY_ALLOWED:
            res.error(f"packages/aur-packages.txt:{lineno}: unexpected forbidden pkg in live-only scope: '{pkg}'")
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
        res.ok("dependency-bleed guard clean (zero forbidden GNOME/KDE target dependencies)")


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
            elif suffix in (".ini", ".kvconfig", ".override") or path.name in ("qt5ct.conf", "qt6ct.conf", "portals.conf"):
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
            elif suffix == ".xml" or path.name == "fonts.conf":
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
    """Enforce systemic Fluent monochrome icon overlay integrity & 100% *-symbolic coverage."""
    icons_dir = REPO_ROOT / "configs" / "icons"
    manifest_path = icons_dir / "fluent-manifest.tsv"
    svg_dir = icons_dir / "fluent-svg"
    if not manifest_path.is_file():
        res.error("configs/icons/fluent-manifest.tsv is missing")
        return

    had_error = False
    manifest_names: set[str] = set()
    seen_pairs: set[tuple[str, str]] = set()
    referenced_svgs: set[str] = set()
    entry_count = 0

    for lineno, raw in enumerate(manifest_path.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 4:
            res.error(f"configs/icons/fluent-manifest.tsv:{lineno}: expected 4 tab-separated columns")
            had_error = True
            continue
        cat, icon_name, svg_file, upstream_path = parts
        if not upstream_path.startswith("assets/") or not upstream_path.endswith(".svg"):
            res.error(f"configs/icons/fluent-manifest.tsv:{lineno}: invalid upstream path '{upstream_path}'")
            had_error = True
        pair = (cat, icon_name)
        if pair in seen_pairs:
            res.error(f"configs/icons/fluent-manifest.tsv:{lineno}: duplicate entry ({cat}, {icon_name})")
            had_error = True
        seen_pairs.add(pair)
        manifest_names.add(icon_name)
        referenced_svgs.add(svg_file)
        entry_count += 1

    # Validate every referenced SVG exists & is well-formed XML, with zero orphaned SVGs
    for svg_file in sorted(referenced_svgs):
        svg_path = svg_dir / svg_file
        if not svg_path.is_file():
            res.error(f"configs/icons/fluent-svg/{svg_file}: missing SVG referenced by fluent-manifest.tsv")
            had_error = True
            continue
        try:
            ET.fromstring(svg_path.read_text(encoding="utf-8"))
        except ET.ParseError as exc:
            res.error(f"configs/icons/fluent-svg/{svg_file}: invalid SVG XML: {exc}")
            had_error = True

    if svg_dir.is_dir():
        for existing in sorted(svg_dir.glob("*.svg")):
            if existing.name not in referenced_svgs:
                res.error(f"configs/icons/fluent-svg/{existing.name}: orphaned SVG not referenced by fluent-manifest.tsv")
                had_error = True

    # Scan apps/, configs/ (excluding configs/icons/), and packages/sfwbar/ for all quoted *-symbolic names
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

    missing_symbolic = sorted(name for name in used_symbolic if name not in manifest_names)
    for name in missing_symbolic:
        refs = ", ".join(sorted(used_symbolic[name])[:3])
        res.error(
            f"unmapped symbolic icon '{name}' (used in {refs}): "
            "add it to configs/icons/fluent-manifest.tsv and run python3 scripts/sync-fluent-icons.py"
        )
        had_error = True

    if not had_error:
        res.ok(
            f"systemic Fluent icon audit passed ({entry_count} mappings, {len(referenced_svgs)} SVGs, "
            f"{len(used_symbolic)}/{len(used_symbolic)} repo *-symbolic icons covered)"
        )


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

    # 2. Python syntax compile check (all .py files + executable Python CLIs under configs/bin)
    py_files = [p for p in iter_repo_files(REPO_ROOT) if p.suffix == ".py"]
    theme_cli = REPO_ROOT / "configs" / "bin" / "kanso-theme-toggle"
    if theme_cli.is_file():
        py_files.append(theme_cli)
        if b"\r\n" in theme_cli.read_bytes():
            res.error("configs/bin/kanso-theme-toggle: CRLF line endings detected (must use LF)")
            had_error = True
    for py_path in py_files:
        try:
            py_compile.compile(str(py_path), doraise=True)
        except py_compile.PyCompileError as exc:
            res.error(f"{py_path.relative_to(REPO_ROOT).as_posix()}: Python syntax error: {exc}")
            had_error = True

    # 3. Bash strict header & shellcheck
    sh_files = [p for p in iter_repo_files(REPO_ROOT) if p.suffix == ".sh"]
    for extra_sh in (
        REPO_ROOT / "configs" / "bin" / "kanso-lock",
        REPO_ROOT / "configs" / "bin" / "kanso-session",
        REPO_ROOT / "archiso" / "airootfs" / "usr" / "local" / "bin" / "kanso-live-session",
        REPO_ROOT / "archiso" / "airootfs" / "usr" / "local" / "bin" / "kanso-calamares-launch",
    ):
        if extra_sh.is_file():
            sh_files.append(extra_sh)
            if b"\r\n" in extra_sh.read_bytes():
                res.error(f"{extra_sh.relative_to(REPO_ROOT).as_posix()}: CRLF line endings detected (must use LF)")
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
    """Verify skel tokens-{dark,light}.css match AcrylicConfig::kanso_default() in acrylic.rs."""
    acrylic_rs = REPO_ROOT / "apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs"
    tokens_dark = REPO_ROOT / "configs/skel/.config/kanso/tokens-dark.css"
    tokens_light = REPO_ROOT / "configs/skel/.config/kanso/tokens-light.css"

    if not acrylic_rs.is_file():
        res.error("Missing apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs")
        return

    src = acrylic_rs.read_text(encoding="utf-8")
    m_fn = re.search(
        r"pub fn kanso_default\(mode: ThemeMode\) -> Self \{(.*?)^\s{4}\}",
        src,
        re.MULTILINE | re.DOTALL,
    )
    if not m_fn:
        res.error("Could not locate AcrylicConfig::kanso_default() in acrylic.rs")
        return

    fn_body = m_fn.group(1)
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

    arms = {
        "dark": (re.search(r"ThemeMode::Dark\s*=>\s*Self\s*\{(.*?)\n\s{12}\}", fn_body, re.DOTALL), tokens_dark),
        "light": (re.search(r"ThemeMode::Light\s*=>\s*Self\s*\{(.*?)\n\s{12}\}", fn_body, re.DOTALL), tokens_light),
    }

    for mode_name, (m_arm, css_path) in arms.items():
        if not m_arm:
            res.error(f"Could not parse ThemeMode::{mode_name.capitalize()} arm in acrylic.rs")
            had_error = True
            continue
        if not css_path.is_file():
            res.error(f"Missing {css_path.relative_to(REPO_ROOT)}")
            had_error = True
            continue

        arm_body = m_arm.group(1)
        css_text = css_path.read_text(encoding="utf-8")
        rel_css = css_path.relative_to(REPO_ROOT)

        for rust_field, css_token in (
            ("surface_opacity", "kanso_bg"),
            ("inner_surface_opacity", "kanso_bg_elevated"),
        ):
            r_val = _extract_rust_float(arm_body, rust_field)
            c_val = _extract_css_alpha(css_text, css_token)
            if r_val is None or c_val is None:
                res.error(
                    f"Could not extract {rust_field} ({r_val}) or {css_token} ({c_val}) for {mode_name} theme"
                )
                had_error = True
            elif abs(r_val - c_val) > 1e-4:
                res.error(
                    f"{rel_css}: @{css_token} alpha ({c_val:.2f}) does not match "
                    f"acrylic.rs {mode_name} {rust_field} ({r_val:.2f})"
                )
                had_error = True

    if not had_error:
        res.ok("Acrylic token defaults in sync (tokens-{dark,light}.css == acrylic.rs)")


CHECKS = {
    "snapshot": check_snapshot,
    "deps": check_deps,
    "configs": check_configs,
    "tokens": check_tokens,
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
