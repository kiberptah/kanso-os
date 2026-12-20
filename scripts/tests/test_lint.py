#!/usr/bin/env python3
"""Unit tests for scripts/lint.py (runs headless with stdlib unittest or pytest)."""

from __future__ import annotations

import importlib.util
import io
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import dep_policy  # noqa: E402
import lint  # noqa: E402


def _load_sync_pacman_conf():
    mod_path = REPO_ROOT / "packages" / "kanso-repo-config" / "sync-pacman-conf.py"
    spec = importlib.util.spec_from_file_location("sync_pacman_conf", mod_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class TestLintGuards(unittest.TestCase):
    def test_taskbar_flyouts_share_clicks_and_motion(self) -> None:
        self.assertEqual(list(lint.taskbar_flyout_violations(REPO_ROOT)), [])
        package = REPO_ROOT / "packages/sfwbar"
        controller = package / "taskbar-flyout.patch"
        media = package / "now-playing.patch"
        read = Path.read_text
        for source, old, new in (
            (controller, "kanso_extrude_anim_close(", "gtk_widget_hide("),
            (controller, "bar_flyout_capture(target, button)", "dismiss_everything()"),
            (media, "bar_flyout_bind(flyout, button);", "gtk_layer_init_for_window(window);"),
            (media, "bar_flyout_bind(flyout, button);",
             'bar_flyout_bind(flyout, button);\n+  g_signal_connect(button, "clicked", cb, NULL);'),
        ):
            def drift(path, *args, **kwargs):
                text = read(path, *args, **kwargs)
                return text.replace(old, new) if path == source else text

            with self.subTest(new=new), patch.object(Path, "read_text", drift):
                errors = list(lint.taskbar_flyout_violations(REPO_ROOT))
                self.assertTrue(any(source.name in error for error in errors), errors)

        with patch.object(lint.configparser.ConfigParser, "get", return_value='type equals "overlay"'):
            errors = list(lint.taskbar_flyout_violations(REPO_ROOT))
            self.assertTrue(any("wayfire.ini" in error for error in errors), errors)

    def test_only_shared_client_can_issue_wayfire_watch_requests(self) -> None:
        with tempfile.TemporaryDirectory() as tmp, patch.object(lint, "REPO_ROOT", Path(tmp)):
            apps = Path(tmp) / "apps"
            client = apps / "kanso-wayfire-ipc/src/lib.rs"
            app = apps / "sample/crates/sample-core/src/ipc.rs"
            client.parent.mkdir(parents=True)
            app.parent.mkdir(parents=True)
            watch = 'const WATCH: &str = "window-rules/events/watch";'
            client.write_text(watch)
            app.write_text('/// Uses window-rules/events/watch via the shared client.\n'
                           f'#[cfg(test)] mod server {{ {watch} }}\n'
                           'const LIST: &str = "window-rules/list-views";\n')
            check = lint.CHECKS["wayfire-ipc"]
            res = lint.LintResult()
            check(res, True)
            self.assertEqual(res.errors, [])

            with app.open("a") as source:
                source.write('fn watch() { json!({"method": r#"window-rules/events/watch"#}); }\n')
            with patch.object(sys, "stderr", io.StringIO()):
                check(res, False)
            self.assertEqual(len(res.errors), 1)
            self.assertIn(str(app.relative_to(tmp)), res.errors[0])
            self.assertIn("kanso-wayfire-ipc", res.errors[0])

    def test_require_isolation_before_nested_session_start(self) -> None:
        fixture = SCRIPTS_DIR / "tests" / "fixtures" / "session-commands.txt"
        commands = fixture.read_text(encoding="utf-8").splitlines()
        for launch in commands:
            self.assertEqual(lint.unguarded_session_line(f"# {launch}\n{launch}"), 2)
        bus = commands[0]
        self.assertEqual(lint.unguarded_session_line(f"{bus}\nexport XDG_RUNTIME_DIR=/tmp/late"), 1)
        runner = "scripts/run-isolated-session.py --"
        self.assertIsNone(lint.unguarded_session_line(f"{runner} {bus}"))
        self.assertEqual(lint.unguarded_session_line(f"{runner} true; {bus}"), 1)
        self.assertIsNone(lint.unguarded_session_line(
            'if [[ $KANSO_ISOLATED_SESSION != "$XDG_RUNTIME_DIR" ]]; then\n'
            f'    exec {runner} bash "$0" "$@"\nfi\n{bus}'
        ))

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

    def test_lint_and_dep_policy_share_single_source_of_truth(self) -> None:
        self.assertIs(lint.FORBIDDEN_PATTERNS, dep_policy.FORBIDDEN_PATTERNS)
        self.assertIs(lint.LIVE_ONLY_ALLOWED, dep_policy.LIVE_ONLY_ALLOWED)
        self.assertIs(lint.is_forbidden_pkg, dep_policy.is_forbidden_pkg)

    def test_check_pkg_deps_direct_and_fixture_db_transitive_guards(self) -> None:
        if shutil.which("bsdtar") is None:
            self.skipTest("bsdtar not available")

        check_script = REPO_ROOT / "scripts" / "check-pkg-deps.sh"

        def add_tar_text(tf: tarfile.TarFile, name: str, text: str) -> None:
            raw = text.encode("utf-8")
            info = tarfile.TarInfo(name)
            info.size = len(raw)
            tf.addfile(info, io.BytesIO(raw))

        def make_pkg(
            tmp: Path,
            name: str,
            depends: list[str],
            *,
            pkgver: str = "1.0-1",
            provides: list[str] | None = None,
        ) -> Path:
            lines = [
                f"pkgname = {name}",
                f"pkgver = {pkgver}",
                *[f"depend = {d}" for d in depends],
                *[f"provides = {p}" for p in (provides or [])],
            ]
            archive = tmp / f"{name}-{pkgver}-x86_64.pkg.tar"
            with tarfile.open(archive, "w") as tf:
                add_tar_text(tf, ".PKGINFO", "\n".join(lines) + "\n")
            return archive

        def make_fixture_db(tmp: Path) -> tuple[Path, Path]:
            dbpath = tmp / "pacman-db"
            sync_dir = dbpath / "sync"
            sync_dir.mkdir(parents=True)
            conf = tmp / "pacman.conf"
            conf.write_text("[options]\nArchitecture = x86_64\n[fixture]\nServer = file:///nonexistent\n", encoding="utf-8")
            pkgs = (
                ("glibc", "2.40-1", [], []),
                ("libpipewire", "1:1.6.12-1", ["glibc"], []),
                ("gtk3", "3.24.43-1", ["glibc>=2.27", "libpipewire=1:1.6.12-1"], []),
                ("wayland", "1.23.1-1", ["glibc"], []),
                ("kwindowsystem", "6.10.0-1", ["glibc"], ["window-capability=1"]),
                ("kvantum", "1.1.3-1", ["window-capability>=1", "glibc"], []),
                ("other-window-user", "1.0-1", ["window-capability>=1"], []),
                ("other-direct-kwin", "1.0-1", ["kwindowsystem"], []),
                ("clean-with-missing-child", "1.0-1", ["does-not-exist"], []),
                ("libadwaita", "1:1.6.0-1", ["glibc"], []),
                ("loupe-like", "1.0-1", ["libadwaita"], []),
                ("kcoreaddons", "6.10.0-1", ["glibc"], []),
                ("kconfig", "6.10.0-1", ["glibc"], []),
                ("ki18n", "6.10.0-1", ["glibc"], []),
                ("kpmcore", "24.12.0-1", ["kcoreaddons", "ki18n"], []),
                ("calamares", "3.4.3-1", ["kpmcore", "libadwaita"], []),
            )
            with tarfile.open(sync_dir / "fixture.db", "w:gz") as tf:
                for name, ver, deps, provs in pkgs:
                    desc = f"%FILENAME%\n{name}-{ver}-x86_64.pkg.tar.zst\n\n%NAME%\n{name}\n\n%VERSION%\n{ver}\n\n"
                    if deps:
                        desc += "%DEPENDS%\n" + "\n".join(deps) + "\n\n"
                    if provs:
                        desc += "%PROVIDES%\n" + "\n".join(provs) + "\n\n"
                    add_tar_text(tf, f"{name}-{ver}/desc", desc)
            return dbpath, conf

        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str)
            dbpath, conf = make_fixture_db(tmp)
            db_args = ["--dbpath", str(dbpath), "--config", str(conf)]

            # 1. Clean target package passes direct & transitive audit
            clean_pkg = make_pkg(tmp, "kanso-clean", ["gtk3", "wayland"])
            proc = subprocess.run(["bash", str(check_script), *db_args, str(clean_pkg)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, proc.stderr)

            # 2. Direct KF6 member (including kwindowsystem) and libadwaita fail for target package
            for bad_dep in ("kwindowsystem", "kconfig", "libadwaita>=1.5"):
                bad_pkg = make_pkg(tmp, f"kanso-bad-{bad_dep.split('>')[0]}", ["gtk3", bad_dep])
                proc = subprocess.run(["bash", str(check_script), *db_args, str(bad_pkg)], capture_output=True, text=True)
                self.assertNotEqual(proc.returncode, 0, f"Expected failure for direct dep {bad_dep}")

            # 3. Missing direct dep, missing transitive dep, and unsatisfied version ALL fail closed
            for label, deps in (
                ("missing-direct", ["no-such-package"]),
                ("missing-transitive", ["clean-with-missing-child"]),
                ("unsatisfied-version", ["glibc>=999"]),
            ):
                pkg = make_pkg(tmp, f"kanso-{label}", deps)
                proc = subprocess.run(["bash", str(check_script), *db_args, str(pkg)], capture_output=True, text=True)
                self.assertNotEqual(proc.returncode, 0, f"Expected fail-closed for {label}")
                self.assertIn("unresolved", proc.stderr)

            # 4. kvantum -> kwindowsystem is allowlisted, while any other parent pulling kwindowsystem fails
            kv_pkg = make_pkg(tmp, "kanso-kvantum-user", ["kvantum"])
            proc = subprocess.run(["bash", str(check_script), *db_args, str(kv_pkg)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, f"kvantum -> kwindowsystem should pass: {proc.stderr}")

            for label, dep in (("non-kvantum-direct", "other-direct-kwin"), ("non-kvantum-virtual", "other-window-user")):
                pkg = make_pkg(tmp, f"kanso-{label}", [dep])
                proc = subprocess.run(["bash", str(check_script), *db_args, str(pkg)], capture_output=True, text=True)
                self.assertNotEqual(proc.returncode, 0, f"Expected failure for {label}")
                self.assertIn("kwindowsystem", proc.stderr)

            # 5. Clean-named direct dep pulling forbidden libadwaita transitively fails
            trans_bad = make_pkg(tmp, "kanso-trans-bad", ["loupe-like"])
            proc = subprocess.run(["bash", str(check_script), *db_args, str(trans_bad)], capture_output=True, text=True)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("libadwaita", proc.stderr)

            # 6. Live-only package allows calamares/kpmcore/KF6 closure, STILL fails if closure pulls libadwaita
            live_ok = make_pkg(tmp, "calamares", ["kpmcore", "kcoreaddons", "kconfig", "ki18n"])
            proc = subprocess.run(
                ["bash", str(check_script), "--allow-live-only", *db_args, str(live_ok)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

            live_tainted = make_pkg(tmp, "kanso-live-wrapper", ["calamares"])
            proc = subprocess.run(
                ["bash", str(check_script), "--allow-live-only", *db_args, str(live_tainted)],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0, "Forbidden transitive dep under live-only pkg must fail")
            self.assertIn("libadwaita", proc.stderr)

            # 7. Batch sibling provides (e.g. wayfire + pixdecor pinned to wayfire-abi=0.11.0.1) resolve cleanly
            wf_pkg = make_pkg(tmp, "wayfire", ["wayland"], pkgver="0.11.0-1.58", provides=["wayfire-abi=0.11.0.1"])
            pix_pkg = make_pkg(tmp, "pixdecor", ["wayfire>=0.11.0", "wayfire-abi=0.11.0.1"], pkgver="0.11.0-20")
            proc = subprocess.run(
                ["bash", str(check_script), *db_args, str(wf_pkg), str(pix_pkg)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

            pix_mismatch = make_pkg(tmp, "pixdecor-old", ["wayfire-abi=0.11.0.2"], pkgver="0.11.0-19")
            proc = subprocess.run(
                ["bash", str(check_script), *db_args, str(wf_pkg), str(pix_mismatch)],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(proc.returncode, 0, "Mismatched wayfire-abi pin must fail closed")


if __name__ == "__main__":
    unittest.main()
