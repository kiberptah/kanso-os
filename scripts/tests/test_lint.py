#!/usr/bin/env python3
"""Unit tests for scripts/lint.py (runs headless with stdlib unittest or pytest)."""

from __future__ import annotations

import importlib.util
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import lint  # noqa: E402


def _load_sync_pacman_conf():
    mod_path = REPO_ROOT / "packages" / "kanso-repo-config" / "sync-pacman-conf.py"
    spec = importlib.util.spec_from_file_location("sync_pacman_conf", mod_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class TestLintGuards(unittest.TestCase):
    def test_forbidden_kde_packages_detected(self) -> None:
        for pkg in (
            "plasma-desktop",
            "plasma-workspace",
            "kf6-kcoreaddons",
            "kcoreaddons",
            "kconfig",
            "kwidgetsaddons",
            "ki18n",
            "kiconthemes",
            "kwindowsystem",
            "solid",
            "kwallet",
            "kio",
            "kwin",
            "kpmcore",
            "calamares",
            "discover",
            "dolphin",
            "sddm",
        ):
            self.assertTrue(lint.is_forbidden_pkg(pkg), f"Expected forbidden: {pkg}")

    def test_forbidden_gnome_packages_detected(self) -> None:
        for pkg in (
            "gnome-shell",
            "gnome-control-center",
            "gnome-software",
            "libadwaita",
            "libadwaita>=1.5",
            "nautilus",
            "file-roller",
            "mutter",
            "gdm",
            "packagekit",
        ):
            self.assertTrue(lint.is_forbidden_pkg(pkg), f"Expected forbidden: {pkg}")

    def test_allowed_kanso_packages_pass(self) -> None:
        for pkg in (
            "wayfire",
            "pixdecor",
            "sfwbar",
            "kanso-launcher",
            "kanso-notifications",
            "kanso-prompter",
            "kanso-switcher",
            "kanso-volume",
            "kanso-calendar",
            "kanso-window-menu",
            "swaync",
            "greetd-regreet",
            "pavucontrol",
            "firefox",
            "adw-gtk-theme",
            "thunar",
            "xfce-polkit",
            "wdisplays",
            "kanshi",
            "power-profiles-daemon",
            "plus-jakarta-sans-font",
            "qt6ct",
            "kvantum",
            "btrfs-assistant",
        ):
            self.assertFalse(lint.is_forbidden_pkg(pkg), f"Expected allowed: {pkg}")

    def test_aur_url_guard_detects_aur_references(self) -> None:
        self.assertTrue(lint.contains_aur_url("https://aur.archlinux.org/paru.git"))
        self.assertTrue(lint.contains_aur_url("https://AUR.ARCHLINUX.ORG/rpc/v5/info"))
        self.assertFalse(lint.contains_aur_url("https://github.com/Morganamilo/paru"))
        self.assertFalse(lint.contains_aur_url("https://codeberg.org/Calamares/calamares"))
        self.assertFalse((REPO_ROOT / "packages" / "aur-packages.txt").exists())

    def test_balanced_css_braces(self) -> None:
        self.assertTrue(lint.check_balanced_braces("window { background: rgba(0, 0, 0, 0.8); /* { */ }"))
        self.assertFalse(lint.check_balanced_braces("window { background: red;"))
        self.assertFalse(lint.check_balanced_braces("window { color: blue; }}"))

    def test_sync_pacman_conf_places_kanso_above_extra_idempotently(self) -> None:
        mod = _load_sync_pacman_conf()
        sample = (
            "[options]\n"
            "#Color\n"
            "#ParallelDownloads = 5\n\n"
            "[core]\n"
            "Include = /etc/pacman.d/mirrorlist\n\n"
            "[extra]\n"
            "Include = /etc/pacman.d/mirrorlist\n\n"
            "#[multilib]\n"
            "#Include = /etc/pacman.d/mirrorlist\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            conf = Path(tmp) / "pacman.conf"
            conf.write_text(sample, encoding="utf-8")
            self.assertTrue(mod.sync_pacman_conf(conf))
            updated = conf.read_text(encoding="utf-8")
            self.assertIn("Color\n", updated)
            self.assertIn("ParallelDownloads = 5\n", updated)
            self.assertIn("[multilib]\nInclude = /etc/pacman.d/kanso-mirrorlist", updated)
            self.assertNotIn("Include = /etc/pacman.d/mirrorlist", updated)
            self.assertLess(
                updated.index("Include = /etc/pacman.d/kanso-repo.conf"),
                updated.index("[extra]"),
            )
            # Second run must be a no-op
            self.assertFalse(mod.sync_pacman_conf(conf))

    def test_check_pkg_deps_direct_and_live_only_guards(self) -> None:
        if shutil.which("bsdtar") is None:
            self.skipTest("bsdtar not available")

        check_script = REPO_ROOT / "scripts" / "check-pkg-deps.sh"

        def make_pkg(tmp: Path, name: str, depends: list[str]) -> Path:
            pkg_dir = tmp / f"{name}-stage"
            pkg_dir.mkdir(parents=True, exist_ok=True)
            lines = [f"pkgname = {name}", "pkgver = 1.0-1", *[f"depend = {d}" for d in depends]]
            (pkg_dir / ".PKGINFO").write_text("\n".join(lines) + "\n", encoding="utf-8")
            archive = tmp / f"{name}-1.0-1-x86_64.pkg.tar"
            subprocess.run(
                ["bsdtar", "-cf", str(archive), "-C", str(pkg_dir), ".PKGINFO"],
                check=True,
                capture_output=True,
            )
            return archive

        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str)

            # 1. Clean target package passes
            clean_pkg = make_pkg(tmp, "kanso-clean", ["gtk3", "wayland"])
            proc = subprocess.run(["bash", str(check_script), str(clean_pkg)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, proc.stderr)

            # 2. Direct KF6 member (including kwindowsystem) fails for target package
            for bad_dep in ("kwindowsystem", "kconfig", "libadwaita>=1.5"):
                bad_pkg = make_pkg(tmp, f"kanso-bad-{bad_dep.split('>')[0]}", ["gtk3", bad_dep])
                proc = subprocess.run(["bash", str(check_script), str(bad_pkg)], capture_output=True, text=True)
                self.assertNotEqual(proc.returncode, 0, f"Expected failure for direct dep {bad_dep}")

            # 3. Live-only package allows calamares/kpmcore/KF6 libs, still rejects GNOME/Plasma
            live_ok = make_pkg(tmp, "calamares", ["kpmcore", "kcoreaddons", "kconfig", "ki18n"])
            proc = subprocess.run(
                ["bash", str(check_script), "--allow-live-only", str(live_ok)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

            live_bad = make_pkg(tmp, "calamares-bad", ["kpmcore", "libadwaita"])
            proc = subprocess.run(
                ["bash", str(check_script), "--allow-live-only", str(live_bad)],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0, "Expected --allow-live-only to still reject libadwaita")

            # 4. Transitive check against system pacman DB when available on Arch
            dbpath = Path("/var/lib/pacman")
            if dbpath.is_dir() and shutil.which("pactree") is not None:
                kv_pkg = make_pkg(tmp, "kanso-kvantum-user", ["kvantum"])
                proc = subprocess.run(
                    ["bash", str(check_script), "--dbpath", str(dbpath), str(kv_pkg)],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(proc.returncode, 0, f"kvantum -> kwindowsystem should be allowlisted: {proc.stderr}")

                # Non-forbidden direct dep ('loupe') pulling forbidden transitive 'libadwaita' must fail
                if (dbpath / "sync" / "extra.db").is_file():
                    trans_bad = make_pkg(tmp, "kanso-trans-bad", ["loupe"])
                    proc = subprocess.run(
                        ["bash", str(check_script), "--dbpath", str(dbpath), str(trans_bad)],
                        capture_output=True,
                        text=True,
                    )
                    self.assertNotEqual(proc.returncode, 0)
                    self.assertIn("libadwaita", proc.stderr)


if __name__ == "__main__":
    unittest.main()
