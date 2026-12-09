#!/usr/bin/env python3
"""Regression tests for Kanso OS external drive automounting, Quick Removal, and pinning."""

from __future__ import annotations

import configparser
import importlib.machinery
import importlib.util
import json
import os
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
AUTOMOUNT_SCRIPT = REPO_ROOT / "configs" / "lib" / "kanso-automount"
STORAGE_HELPER = REPO_ROOT / "configs" / "lib" / "kanso-storage-helper"
STORAGE_SKEL_INI = REPO_ROOT / "configs" / "skel" / ".config" / "kanso" / "storage.ini"
UDISKS_CONF = REPO_ROOT / "configs" / "etc" / "udisks2" / "mount_options.conf"
UDEV_CACHE_RULE = REPO_ROOT / "configs" / "etc" / "udev" / "rules.d" / "50-kanso-usb-storage-cache.rules"
PACKAGES_LIST = REPO_ROOT / "archiso" / "packages.x86_64"
DESKTOP_PKGBUILD = REPO_ROOT / "packages" / "kanso-desktop-config" / "PKGBUILD"


def _load_automount_module():
    loader = importlib.machinery.SourceFileLoader("kanso_automount_mod", str(AUTOMOUNT_SCRIPT))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def _make_executable(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


class _HelperHarness:
    """Isolated sandbox with fake findmnt/mount/umount/blkid/chattr/systemctl for testing kanso-storage-helper."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.bin_dir = root / "bin"
        self.mnt_root = root / "mnt"
        self.fstab = root / "fstab"
        self.state_file = root / "state.json"
        self.log_file = root / "calls.log"
        self.bin_dir.mkdir(parents=True, exist_ok=True)
        self.mnt_root.mkdir(parents=True, exist_ok=True)
        self.fstab.write_text("UUID=root-0 / btrfs defaults 0 0\n", encoding="utf-8")
        self.write_state(mounts={}, blkid={}, busy_mounts=[], fail_remount=[], fail_mount=[])
        self._install_stubs()

    def write_state(
        self,
        *,
        mounts: dict[str, str],
        blkid: dict[str, str],
        busy_mounts: list[str] | None = None,
        fail_remount: list[str] | None = None,
        fail_mount: list[str] | None = None,
    ) -> None:
        self.state_file.write_text(
            json.dumps(
                {
                    "mounts": mounts,
                    "blkid": blkid,
                    "busy_mounts": busy_mounts or [],
                    "fail_remount": fail_remount or [],
                    "fail_mount": fail_mount or [],
                }
            ),
            encoding="utf-8",
        )

    def read_state(self) -> dict:
        return json.loads(self.state_file.read_text(encoding="utf-8"))

    def read_calls(self) -> list[str]:
        if not self.log_file.exists():
            return []
        return self.log_file.read_text(encoding="utf-8").splitlines()

    def _install_stubs(self) -> None:
        # Fake findmnt faithfully reproducing util-linux --target vs --mountpoint semantics:
        # --target succeeds on any existing path (resolving to /), while --mountpoint succeeds
        # only when the exact path is in state["mounts"].
        _make_executable(
            self.bin_dir / "findmnt",
            textwrap.dedent(
                """\
                #!/usr/bin/env python3
                import json, os, sys
                state = json.load(open(os.environ["HARNESS_STATE"]))
                mounts = state["mounts"]
                args = sys.argv[1:]
                col = ""
                mode = ""
                arg_val = ""
                i = 0
                while i < len(args):
                    a = args[i]
                    if a == "-o" and i + 1 < len(args):
                        col = args[i + 1]
                        i += 2
                    elif a in ("--mountpoint", "--target", "--source") and i + 1 < len(args):
                        mode = a
                        arg_val = args[i + 1]
                        i += 2
                    else:
                        i += 1
                if mode == "--mountpoint":
                    if arg_val in mounts:
                        if col == "SOURCE":
                            print(mounts[arg_val])
                        else:
                            print(arg_val)
                        sys.exit(0)
                    sys.exit(1)
                elif mode == "--target":
                    # Mirror real findmnt --target: succeeds if path exists on root fs!
                    if arg_val in mounts:
                        print(mounts[arg_val] if col == "SOURCE" else arg_val)
                        sys.exit(0)
                    if os.path.exists(arg_val):
                        print("/dev/root" if col == "SOURCE" else "/")
                        sys.exit(0)
                    sys.exit(1)
                elif mode == "--source":
                    for mp, src in mounts.items():
                        if src == arg_val:
                            print(mp if col == "TARGET" else src)
                            sys.exit(0)
                    sys.exit(1)
                sys.exit(1)
                """
            ),
        )

        _make_executable(
            self.bin_dir / "blkid",
            textwrap.dedent(
                """\
                #!/usr/bin/env python3
                import json, os, sys
                state = json.load(open(os.environ["HARNESS_STATE"]))
                if len(sys.argv) >= 3 and sys.argv[1] == "-U":
                    dev = state["blkid"].get(sys.argv[2], "")
                    if dev:
                        print(dev)
                        sys.exit(0)
                sys.exit(2)
                """
            ),
        )

        _make_executable(
            self.bin_dir / "mount",
            textwrap.dedent(
                """\
                #!/usr/bin/env python3
                import json, os, sys
                state_path = os.environ["HARNESS_STATE"]
                log_path = os.environ["HARNESS_LOG"]
                fstab_path = os.environ["KANSO_STORAGE_TEST_FSTAB"]
                with open(log_path, "a", encoding="utf-8") as lf:
                    lf.write("mount " + " ".join(sys.argv[1:]) + "\\n")
                state = json.load(open(state_path))
                remount = False
                target = ""
                i = 1
                while i < len(sys.argv):
                    if sys.argv[i] == "-o" and i + 1 < len(sys.argv):
                        if "remount" in sys.argv[i + 1].split(","):
                            remount = True
                        i += 2
                    else:
                        target = sys.argv[i]
                        i += 1
                if remount:
                    if target not in state["mounts"] or target in state["fail_remount"]:
                        sys.exit(32)
                    sys.exit(0)
                if target in state["fail_mount"]:
                    sys.exit(32)
                # Look up UUID in fstab and map via blkid
                dev = "/dev/fake"
                for ln in open(fstab_path, encoding="utf-8"):
                    parts = ln.strip().split()
                    if len(parts) >= 2 and parts[1] == target and parts[0].startswith("UUID="):
                        uuid = parts[0].split("=", 1)[1]
                        dev = state["blkid"].get(uuid, dev)
                state["mounts"][target] = dev
                json.dump(state, open(state_path, "w", encoding="utf-8"))
                sys.exit(0)
                """
            ),
        )

        _make_executable(
            self.bin_dir / "umount",
            textwrap.dedent(
                """\
                #!/usr/bin/env python3
                import json, os, sys
                state_path = os.environ["HARNESS_STATE"]
                log_path = os.environ["HARNESS_LOG"]
                with open(log_path, "a", encoding="utf-8") as lf:
                    lf.write("umount " + " ".join(sys.argv[1:]) + "\\n")
                state = json.load(open(state_path))
                target = sys.argv[-1]
                if target not in state["mounts"] or target in state["busy_mounts"]:
                    sys.exit(32)
                del state["mounts"][target]
                json.dump(state, open(state_path, "w", encoding="utf-8"))
                sys.exit(0)
                """
            ),
        )

        for tool in ("chattr", "systemctl"):
            _make_executable(
                self.bin_dir / tool,
                textwrap.dedent(
                    f"""\
                    #!/usr/bin/env bash
                    printf '%s %s\\n' "{tool}" "$*" >> "$HARNESS_LOG"
                    exit 0
                    """
                ),
            )

    def run(self, *args: str) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        env["PATH"] = f"{self.bin_dir}:{env.get('PATH', '')}"
        env["KANSO_STORAGE_TEST_FSTAB"] = str(self.fstab)
        env["KANSO_STORAGE_TEST_MNT_ROOT"] = str(self.mnt_root)
        env["HARNESS_STATE"] = str(self.state_file)
        env["HARNESS_LOG"] = str(self.log_file)
        return subprocess.run(
            [str(STORAGE_HELPER), *args],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )


class TestStorageAutomount(unittest.TestCase):
    def test_default_skel_storage_ini_enables_automount_and_quick_removal(self) -> None:
        self.assertTrue(STORAGE_SKEL_INI.is_file())
        parser = configparser.ConfigParser()
        parser.read(STORAGE_SKEL_INI, encoding="utf-8")
        self.assertTrue(parser.getboolean("storage", "auto_mount"))
        self.assertTrue(parser.getboolean("storage", "quick_removal"))

    def test_udisks_mount_options_preserves_btrfs_allow_and_adds_commit(self) -> None:
        text = UDISKS_CONF.read_text(encoding="utf-8")
        self.assertIn("[defaults]", text)
        self.assertIn("btrfs_allow=", text)
        self.assertIn("compress", text)
        self.assertIn(",commit", text)

    def test_udev_usb_cache_rule_is_removed(self) -> None:
        self.assertFalse(UDEV_CACHE_RULE.exists())
        pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        self.assertNotIn("50-kanso-usb-storage-cache.rules", pkg)

    def test_archiso_includes_exfat_and_ntfs_tools(self) -> None:
        pkgs = {
            ln.strip()
            for ln in PACKAGES_LIST.read_text(encoding="utf-8").splitlines()
            if ln.strip() and not ln.lstrip().startswith("#")
        }
        self.assertIn("exfatprogs", pkgs)
        self.assertIn("ntfs-3g", pkgs)
        self.assertIn("ntfsprogs", pkgs)

    def test_desktop_config_pkgbuild_installs_storage_stack(self) -> None:
        pkg = DESKTOP_PKGBUILD.read_text(encoding="utf-8")
        for needle in (
            "etc/udisks2/mount_options.conf",
            "lib/kanso-automount",
            "lib/kanso-storage-helper",
            "kanso-automount.service",
        ):
            self.assertIn(needle, pkg)

    def test_storage_helper_has_strict_header_and_uses_mountpoint_flag(self) -> None:
        text = STORAGE_HELPER.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("#!/usr/bin/env bash\nset -euo pipefail\n"))
        self.assertIn("nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev", text)
        self.assertIn("chattr +i", text)
        self.assertIn("chattr -i", text)
        self.assertIn("--mountpoint", text)
        self.assertNotIn("--target", text)

    def test_storage_helper_pin_mounts_on_first_pin_and_unpins_unplugged_drive(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            h.write_state(
                mounts={"/run/media/test/Games": "/dev/sdc1"},
                blkid={"AAA-111": "/dev/sdc1"},
            )

            # 1. First-time pin must unmount /run/media path, create /mnt/Games, write fstab,
            #    and actually mount /mnt/Games (not fall into `mount -o remount`).
            res = h.run(
                "pin",
                "--uuid", "AAA-111",
                "--name", "Games",
                "--fstype", "ext4",
                "--uid", "1000",
                "--gid", "1000",
                "--quick-removal", "1",
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr)
            games_dir = h.mnt_root / "Games"
            self.assertTrue(games_dir.is_dir())
            state = h.read_state()
            self.assertEqual(state["mounts"].get(str(games_dir)), "/dev/sdc1")
            self.assertNotIn("/run/media/test/Games", state["mounts"])
            fstab_text = h.fstab.read_text(encoding="utf-8")
            self.assertIn(f"UUID=AAA-111 {games_dir} ext4 ", fstab_text)
            self.assertIn("dirsync,commit=1", fstab_text)
            calls = h.read_calls()
            self.assertIn(f"chattr +i {games_dir}", calls)
            self.assertIn(f"mount {games_dir}", calls)

            # 2. Simulate unplugging the drive (mountpoint dir still exists on disk, not mounted).
            #    Unpin must succeed, skip umount, clear chattr -i, and remove the empty directory.
            h.write_state(mounts={}, blkid={})
            h.log_file.unlink(missing_ok=True)
            res_unpin = h.run("unpin", "--uuid", "AAA-111")
            self.assertEqual(res_unpin.returncode, 0, msg=res_unpin.stderr)
            self.assertFalse(games_dir.exists())
            self.assertNotIn("UUID=AAA-111", h.fstab.read_text(encoding="utf-8"))
            unpin_calls = h.read_calls()
            self.assertFalse(any(c.startswith("umount ") for c in unpin_calls))
            self.assertIn(f"chattr -i {games_dir}", unpin_calls)

    def test_storage_helper_pin_accepts_existing_empty_mountpoint(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            archive_dir = h.mnt_root / "Archive"
            archive_dir.mkdir()
            h.write_state(mounts={}, blkid={"BBB-222": "/dev/sdd1"})

            res = h.run(
                "pin",
                "--uuid", "BBB-222",
                "--name", "Archive",
                "--fstype", "ntfs",
                "--uid", "1000",
                "--gid", "1000",
                "--quick-removal", "1",
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr)
            self.assertEqual(h.read_state()["mounts"].get(str(archive_dir)), "/dev/sdd1")
            self.assertIn(f"UUID=BBB-222 {archive_dir} ntfs3 ", h.fstab.read_text(encoding="utf-8"))

    def test_storage_helper_sync_policy_reports_remounted_busy_and_skips_unplugged(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            ok_dir = h.mnt_root / "RemountOk"
            busy_dir = h.mnt_root / "BusyDrive"
            unplugged_dir = h.mnt_root / "Unplugged"
            for d in (ok_dir, busy_dir, unplugged_dir):
                d.mkdir()

            h.fstab.write_text(
                "UUID=root-0 / btrfs defaults 0 0\n\n"
                "# >>> kanso-storage-pins (managed by kanso-storage-helper; do not edit inside this block)\n"
                f"UUID=U1 {ok_dir} ext4 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,dirsync,commit=1 0 0\n"
                f"UUID=U2 {busy_dir} ntfs3 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,uid=1000,gid=1000,iocharset=utf8,dirsync 0 0\n"
                f"UUID=U3 {unplugged_dir} vfat nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,uid=1000,gid=1000,utf8=1,shortname=mixed,flush 0 0\n"
                "# <<< kanso-storage-pins\n",
                encoding="utf-8",
            )
            h.write_state(
                mounts={str(ok_dir): "/dev/sdc1", str(busy_dir): "/dev/sdd1"},
                blkid={"U1": "/dev/sdc1", "U2": "/dev/sdd1"},
                busy_mounts=[str(busy_dir)],
                fail_remount=[str(busy_dir)],
            )

            res = h.run("sync-policy", "--quick-removal", "0", "--remount")
            self.assertEqual(res.returncode, 0, msg=res.stderr)
            out_lines = [ln.strip() for ln in res.stdout.splitlines()]
            self.assertIn(f"remounted:{ok_dir}", out_lines)
            self.assertIn(f"busy:{busy_dir}", out_lines)
            self.assertFalse(any(str(unplugged_dir) in ln for ln in out_lines))
            fstab_after = h.fstab.read_text(encoding="utf-8")
            self.assertNotIn("dirsync", fstab_after)
            self.assertNotIn("commit=1", fstab_after)
            self.assertNotIn(",flush", fstab_after)

    def test_storage_helper_scopes_quick_removal_to_external_pins_only(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            h.write_state(
                mounts={},
                blkid={"INT-1": "/dev/nvme1n1p1", "EXT-1": "/dev/sdc1"},
            )

            # Pin an internal NVMe partition even if --quick-removal 1 is passed:
            # helper must tag `# kanso-bus=internal` and omit dirsync/commit=1.
            res_int = h.run(
                "pin",
                "--uuid", "INT-1",
                "--name", "InternalData",
                "--fstype", "ext4",
                "--uid", "1000",
                "--gid", "1000",
                "--external", "0",
                "--quick-removal", "1",
            )
            self.assertEqual(res_int.returncode, 0, msg=res_int.stderr)

            # Pin an external USB partition with Quick Removal enabled.
            res_ext = h.run(
                "pin",
                "--uuid", "EXT-1",
                "--name", "ExternalGames",
                "--fstype", "ext4",
                "--uid", "1000",
                "--gid", "1000",
                "--external", "1",
                "--quick-removal", "1",
            )
            self.assertEqual(res_ext.returncode, 0, msg=res_ext.stderr)

            fstab_lines = h.fstab.read_text(encoding="utf-8").splitlines()
            int_line = next(ln for ln in fstab_lines if "UUID=INT-1 " in ln)
            ext_line = next(ln for ln in fstab_lines if "UUID=EXT-1 " in ln)
            self.assertIn("# kanso-bus=internal", int_line)
            self.assertNotIn("dirsync", int_line)
            self.assertNotIn("commit=1", int_line)
            self.assertNotIn("flush", int_line)
            self.assertNotIn("# kanso-bus=internal", ext_line)
            self.assertIn("dirsync,commit=1", ext_line)

            # sync-policy (both ON and OFF) must leave the internal pin untouched and unremounted.
            h.log_file.unlink(missing_ok=True)
            res_sync_on = h.run("sync-policy", "--quick-removal", "1", "--remount")
            self.assertEqual(res_sync_on.returncode, 0, msg=res_sync_on.stderr)
            int_dir = h.mnt_root / "InternalData"
            ext_dir = h.mnt_root / "ExternalGames"
            self.assertNotIn(f"remounted:{int_dir}", res_sync_on.stdout)
            self.assertIn(f"remounted:{ext_dir}", res_sync_on.stdout)
            fstab_after = h.fstab.read_text(encoding="utf-8").splitlines()
            int_line_after = next(ln for ln in fstab_after if "UUID=INT-1 " in ln)
            self.assertEqual(int_line_after, int_line)
            self.assertNotIn("dirsync", int_line_after)
            self.assertNotIn("commit=1", int_line_after)

    def test_storage_helper_sync_policy_clears_commit_interval_on_remount_off(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            ext4_dir = h.mnt_root / "UsbExt4"
            ext3_dir = h.mnt_root / "UsbExt3"
            btrfs_dir = h.mnt_root / "UsbBtrfs"
            vfat_dir = h.mnt_root / "UsbFat"
            int_dir = h.mnt_root / "InternalExt4"
            for d in (ext4_dir, ext3_dir, btrfs_dir, vfat_dir, int_dir):
                d.mkdir()

            h.fstab.write_text(
                "UUID=root-0 / btrfs defaults 0 0\n\n"
                "# >>> kanso-storage-pins (managed by kanso-storage-helper; do not edit inside this block)\n"
                f"UUID=U1 {ext4_dir} ext4 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,dirsync,commit=1 0 0\n"
                f"UUID=U2 {ext3_dir} ext3 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,dirsync,commit=1 0 0\n"
                f"UUID=U3 {btrfs_dir} btrfs nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,dirsync,commit=1 0 0\n"
                f"UUID=U4 {vfat_dir} vfat nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,uid=1000,gid=1000,utf8=1,shortname=mixed,flush 0 0\n"
                f"UUID=U5 {int_dir} ext4 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev 0 0 # kanso-bus=internal\n"
                "# <<< kanso-storage-pins\n",
                encoding="utf-8",
            )
            h.write_state(
                mounts={
                    str(ext4_dir): "/dev/sdc1",
                    str(ext3_dir): "/dev/sdd1",
                    str(btrfs_dir): "/dev/sde1",
                    str(vfat_dir): "/dev/sdf1",
                    str(int_dir): "/dev/nvme1n1p1",
                },
                blkid={
                    "U1": "/dev/sdc1",
                    "U2": "/dev/sdd1",
                    "U3": "/dev/sde1",
                    "U4": "/dev/sdf1",
                    "U5": "/dev/nvme1n1p1",
                },
            )

            res = h.run("sync-policy", "--quick-removal", "0", "--remount")
            self.assertEqual(res.returncode, 0, msg=res.stderr)
            calls = h.read_calls()
            self.assertIn(f"mount -o remount,commit=5 {ext4_dir}", calls)
            self.assertIn(f"mount -o remount,commit=5 {ext3_dir}", calls)
            self.assertIn(f"mount -o remount,commit=30 {btrfs_dir}", calls)
            self.assertIn(f"mount -o remount {vfat_dir}", calls)
            self.assertFalse(any(str(int_dir) in c for c in calls))

            fstab_after = h.fstab.read_text(encoding="utf-8")
            self.assertNotIn("commit=", fstab_after)
            self.assertNotIn("dirsync", fstab_after)
            self.assertNotIn(",flush", fstab_after)
            self.assertIn("# kanso-bus=internal", fstab_after)

    def test_storage_helper_pin_rejects_symlink_and_nonempty_before_unmount(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            real_dir = h.root / "elsewhere"
            real_dir.mkdir()
            sym_target = h.mnt_root / "SymlinkTarget"
            sym_target.symlink_to(real_dir)
            nonempty_target = h.mnt_root / "NonEmptyTarget"
            nonempty_target.mkdir()
            (nonempty_target / "existing.txt").write_text("keep", encoding="utf-8")

            orig_fstab = h.fstab.read_text(encoding="utf-8")
            h.write_state(
                mounts={"/run/media/test/Photos": "/dev/sdc1"},
                blkid={"SYM-1": "/dev/sdc1"},
            )

            # Symlink target must fail BEFORE unmounting /run/media/test/Photos.
            res_sym = h.run(
                "pin",
                "--uuid", "SYM-1",
                "--name", "SymlinkTarget",
                "--fstype", "ext4",
                "--uid", "1000",
                "--gid", "1000",
                "--quick-removal", "1",
            )
            self.assertNotEqual(res_sym.returncode, 0)
            self.assertIn("symlink", res_sym.stderr.lower())
            self.assertIn("/run/media/test/Photos", h.read_state()["mounts"])
            self.assertEqual(h.fstab.read_text(encoding="utf-8"), orig_fstab)
            self.assertFalse(any(c.startswith("umount ") for c in h.read_calls()))

            # Non-empty directory target must also fail BEFORE unmounting cur_mnt.
            res_ne = h.run(
                "pin",
                "--uuid", "SYM-1",
                "--name", "NonEmptyTarget",
                "--fstype", "ext4",
                "--uid", "1000",
                "--gid", "1000",
                "--quick-removal", "1",
            )
            self.assertNotEqual(res_ne.returncode, 0)
            self.assertIn("not empty", res_ne.stderr.lower())
            self.assertIn("/run/media/test/Photos", h.read_state()["mounts"])
            self.assertEqual(h.fstab.read_text(encoding="utf-8"), orig_fstab)
            self.assertFalse(any(c.startswith("umount ") for c in h.read_calls()))

    def test_storage_helper_pin_rolls_back_fstab_and_target_on_mount_failure(self) -> None:
        if os.geteuid() == 0:
            self.skipTest("Helper sandbox test requires non-root execution")

        with tempfile.TemporaryDirectory() as tmp:
            h = _HelperHarness(Path(tmp))
            orig_fstab = (
                "UUID=root-0 / btrfs defaults 0 0\n\n"
                "# >>> kanso-storage-pins (managed by kanso-storage-helper; do not edit inside this block)\n"
                f"UUID=KEEP-1 {h.mnt_root / 'Existing'} ext4 nofail,users 0 0\n"
                "# <<< kanso-storage-pins\n"
            )
            h.fstab.write_text(orig_fstab, encoding="utf-8")
            broken_dir = h.mnt_root / "BrokenDrive"
            h.write_state(
                mounts={},
                blkid={"FAIL-1": "/dev/sde1"},
                fail_mount=[str(broken_dir)],
            )

            res = h.run(
                "pin",
                "--uuid", "FAIL-1",
                "--name", "BrokenDrive",
                "--fstype", "ntfs",
                "--uid", "1000",
                "--gid", "1000",
                "--quick-removal", "1",
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("failed to mount", res.stderr.lower())
            self.assertEqual(h.fstab.read_text(encoding="utf-8"), orig_fstab)
            self.assertFalse(broken_dir.exists())
            calls = h.read_calls()
            self.assertGreaterEqual(calls.count("systemctl daemon-reload"), 2)
            self.assertIn(f"chattr -i {broken_dir}", calls)
            self.assertEqual(list(h.root.glob(".fstab.kanso.bak.*")), [])

    def test_automount_candidate_filtering_hotplug_scoping_and_quick_removal_options(self) -> None:
        mod = _load_automount_module()
        self.assertGreaterEqual(mod.MOUNT_TIMEOUT_MSEC, 10000)
        self.assertIn("mmc", mod.EXTERNAL_BUSES)

        self.assertEqual(mod.quick_removal_options("vfat", True), "flush")
        self.assertEqual(mod.quick_removal_options("ext4", True), "dirsync,commit=1")
        self.assertEqual(mod.quick_removal_options("btrfs", True), "dirsync,commit=1")
        self.assertEqual(mod.quick_removal_options("exfat", True), "dirsync")
        self.assertEqual(mod.quick_removal_options("ntfs", True), "dirsync")
        self.assertEqual(mod.quick_removal_options("ext4", False), "")

        # Config loading fallback and overrides
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "storage.ini"
            self.assertEqual(mod.load_storage_config(cfg), (True, True))
            cfg.write_text("[storage]\nauto_mount = false\nquick_removal = false\n", encoding="utf-8")
            self.assertEqual(mod.load_storage_config(cfg), (False, False))

        objects = {
            "/org/freedesktop/UDisks2/drives/usb_ssd": {
                mod.DRIVE_IFACE: {
                    "ConnectionBus": "usb",
                    "Removable": False,
                    "MediaRemovable": False,
                }
            },
            "/org/freedesktop/UDisks2/drives/sd_card": {
                mod.DRIVE_IFACE: {
                    "ConnectionBus": "mmc",
                    "Removable": False,
                    "MediaRemovable": False,
                }
            },
            "/org/freedesktop/UDisks2/drives/internal_nvme": {
                mod.DRIVE_IFACE: {
                    "ConnectionBus": "pci",
                    "Removable": False,
                    "MediaRemovable": False,
                }
            },
            # Eligible unmounted USB SSD partition (even with Removable=False!)
            "/org/freedesktop/UDisks2/block_devices/sdb1": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/usb_ssd",
                    "Device": list(b"/dev/sdb1\x00"),
                    "HintIgnore": False,
                    "HintSystem": False,
                    "IdUsage": "filesystem",
                    "IdType": "ext4",
                    "Configuration": [],
                },
                mod.FS_IFACE: {"MountPoints": []},
            },
            # Pinned USB partition (has fstab entry without noauto) -> mount with empty opts
            "/org/freedesktop/UDisks2/block_devices/sdb2": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/usb_ssd",
                    "Device": list(b"/dev/sdb2\x00"),
                    "HintIgnore": False,
                    "HintSystem": False,
                    "IdUsage": "filesystem",
                    "IdType": "exfat",
                    "Configuration": [("fstab", {"opts": list(b"nofail,users\x00")})],
                },
                mod.FS_IFACE: {"MountPoints": []},
            },
            # MMC card partition -> eligible
            "/org/freedesktop/UDisks2/block_devices/mmcblk0p1": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/sd_card",
                    "Device": list(b"/dev/mmcblk0p1\x00"),
                    "HintIgnore": False,
                    "HintSystem": False,
                    "IdUsage": "filesystem",
                    "IdType": "vfat",
                    "Configuration": [],
                },
                mod.FS_IFACE: {"MountPoints": []},
            },
            # Explicit noauto fstab entry -> must skip
            "/org/freedesktop/UDisks2/block_devices/sdb3": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/usb_ssd",
                    "Device": list(b"/dev/sdb3\x00"),
                    "HintIgnore": False,
                    "HintSystem": False,
                    "IdUsage": "filesystem",
                    "IdType": "vfat",
                    "Configuration": [("fstab", {"opts": list(b"noauto,users\x00")})],
                },
                mod.FS_IFACE: {"MountPoints": []},
            },
            # Internal NVMe -> must skip
            "/org/freedesktop/UDisks2/block_devices/nvme0n1p2": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/internal_nvme",
                    "Device": list(b"/dev/nvme0n1p2\x00"),
                    "HintIgnore": False,
                    "HintSystem": True,
                    "IdUsage": "filesystem",
                    "IdType": "btrfs",
                    "Configuration": [],
                },
                mod.FS_IFACE: {"MountPoints": []},
            },
            # Already mounted USB partition -> must skip
            "/org/freedesktop/UDisks2/block_devices/sdb4": {
                mod.BLOCK_IFACE: {
                    "Drive": "/org/freedesktop/UDisks2/drives/usb_ssd",
                    "Device": list(b"/dev/sdb4\x00"),
                    "HintIgnore": False,
                    "HintSystem": False,
                    "IdUsage": "filesystem",
                    "IdType": "vfat",
                    "Configuration": [],
                },
                mod.FS_IFACE: {"MountPoints": [list(b"/run/media/test/USB\x00")]},
            },
        }

        cands = mod.collect_mount_candidates(objects, quick_removal=True)
        self.assertEqual(
            cands,
            [
                ("/org/freedesktop/UDisks2/block_devices/mmcblk0p1", "/dev/mmcblk0p1", "flush", False),
                ("/org/freedesktop/UDisks2/block_devices/sdb1", "/dev/sdb1", "dirsync,commit=1", False),
                ("/org/freedesktop/UDisks2/block_devices/sdb2", "/dev/sdb2", "", True),
            ],
        )

        # Hotplug scoping: only newly added path should be returned, leaving ejected sdb1 unmounted.
        scoped = mod.collect_mount_candidates(
            objects,
            quick_removal=True,
            only_paths={"/org/freedesktop/UDisks2/block_devices/mmcblk0p1"},
        )
        self.assertEqual(
            scoped,
            [("/org/freedesktop/UDisks2/block_devices/mmcblk0p1", "/dev/mmcblk0p1", "flush", False)],
        )

    def test_automount_logind_lock_check_uses_user_self_display(self) -> None:
        mod = _load_automount_module()

        class FakeVariant:
            def __init__(self, value):
                self._value = value

            def unpack(self):
                return self._value

        class FakeBus:
            def __init__(self, locked: bool):
                self.locked = locked
                self.calls: list[tuple[str, str, str]] = []

            def call_sync(self, bus_name, obj_path, iface, method, params, *_rest):
                self.calls.append((obj_path, iface, method))
                if obj_path == "/org/freedesktop/login1/user/self":
                    return FakeVariant((("31", "/org/freedesktop/login1/session/_331"),))
                if obj_path == "/org/freedesktop/login1/session/_331":
                    return FakeVariant((self.locked,))
                raise AssertionError(f"Unexpected D-Bus call to {obj_path}")

        with mock.patch.object(mod, "is_hyprlock_running", return_value=False):
            bus_locked = FakeBus(locked=True)
            self.assertTrue(mod.is_session_locked(bus_locked))
            self.assertEqual(
                [c[0] for c in bus_locked.calls],
                ["/org/freedesktop/login1/user/self", "/org/freedesktop/login1/session/_331"],
            )

            bus_unlocked = FakeBus(locked=False)
            self.assertFalse(mod.is_session_locked(bus_unlocked))

    def test_automount_timeout_and_already_mounted_do_not_retry_fallback(self) -> None:
        mod = _load_automount_module()

        class FakeErr:
            def __init__(self, msg: str, timed_out: bool = False):
                self.message = msg
                self._timed_out = timed_out

            def matches(self, _quark, _code) -> bool:
                return self._timed_out

        self.assertFalse(mod.should_retry_without_options(FakeErr("Timeout was reached", timed_out=True)))
        self.assertFalse(mod.should_retry_without_options(FakeErr("org.freedesktop.DBus.Error.NoReply")))
        self.assertFalse(mod.should_retry_without_options(FakeErr("Device is already mounted")))
        self.assertTrue(mod.should_retry_without_options(FakeErr("Mount option `commit=1' is not allowed")))


_PKEXEC_HARNESS = r"""
set -euo pipefail
helper="$1"; shift
eval "$(sed -n -e '/^die() {/,/^}/p' -e '/^verify_pkexec_caller_ids() {/,/^}/p' "${helper}")"
declare -F die >/dev/null && declare -F verify_pkexec_caller_ids >/dev/null || { echo "extraction failed" >&2; exit 97; }
id() {
    if [[ "${1:-}" == "-u" ]]; then echo "${STUB_EUID}"; else command id "$@"; fi
}
getent() {
    [[ "$1" == "passwd" ]] || return 2
    case "$2" in
        1000) echo "alice:x:1000:1000::/home/alice:/bin/bash" ;;
        1001) echo "bob:x:1001:2001::/home/bob:/bin/bash" ;;
        *) return 2 ;;
    esac
}
verify_pkexec_caller_ids "$1" "$2"
echo "ACCEPTED"
"""


class TestStorageHelperPkexecCallerIds(unittest.TestCase):
    """Behavioral tests for kanso-storage-helper verify_pkexec_caller_ids (PKEXEC_UID binding)."""

    def _verify(self, req_uid: str, req_gid: str, *, euid: str = "0", pkexec_uid: str | None = None):
        env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "STUB_EUID": euid, "LC_ALL": "C"}
        if pkexec_uid is not None:
            env["PKEXEC_UID"] = pkexec_uid
        proc = subprocess.run(
            ["bash", "-c", _PKEXEC_HARNESS, "harness", str(STORAGE_HELPER), req_uid, req_gid],
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=10,
        )
        self.assertNotEqual(proc.returncode, 97, msg="failed to extract helper functions")
        return proc

    def assertAccepted(self, proc) -> None:
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertEqual(proc.stdout.strip(), "ACCEPTED")

    def assertRejected(self, proc, needle: str) -> None:
        self.assertEqual(proc.returncode, 1, msg=proc.stdout)
        self.assertNotIn("ACCEPTED", proc.stdout)
        self.assertIn(needle, proc.stderr)

    def test_matching_uid_and_primary_gid_accepted(self) -> None:
        self.assertAccepted(self._verify("1000", "1000", pkexec_uid="1000"))
        self.assertAccepted(self._verify("1001", "2001", pkexec_uid="1001"))

    def test_mismatched_uid_rejected(self) -> None:
        self.assertRejected(
            self._verify("0", "0", pkexec_uid="1000"),
            "requested uid (0) does not match invoking user PKEXEC_UID (1000)",
        )
        self.assertRejected(self._verify("1001", "2001", pkexec_uid="1000"), "does not match invoking user")

    def test_mismatched_or_unknown_gid_rejected(self) -> None:
        self.assertRejected(
            self._verify("1000", "0", pkexec_uid="1000"),
            "requested gid (0) does not match primary gid (1000) for PKEXEC_UID (1000)",
        )
        self.assertRejected(self._verify("4242", "4242", pkexec_uid="4242"), "primary gid (unknown)")

    def test_non_numeric_pkexec_uid_rejected(self) -> None:
        self.assertRejected(self._verify("1000", "1000", pkexec_uid="1000 ; id"), "invalid PKEXEC_UID")

    def test_missing_pkexec_uid_skips_binding_for_direct_root_invocation(self) -> None:
        # Direct root use (not via pkexec) has no invoking user to bind to; the check is skipped.
        self.assertAccepted(self._verify("1000", "1000"))
        self.assertAccepted(self._verify("1000", "1000", pkexec_uid=""))

    def test_non_root_callers_are_not_bound(self) -> None:
        # Unprivileged (test-mode) runs cannot escalate, so PKEXEC_UID is only enforced as root.
        self.assertAccepted(self._verify("1001", "2001", euid="1000", pkexec_uid="1000"))

    def test_pin_verifies_caller_before_any_mutation(self) -> None:
        text = STORAGE_HELPER.read_text(encoding="utf-8")
        body = text[text.index("cmd_pin() {") :]
        body = body[: body.index("\n}\n")]
        verify = body.index('verify_pkexec_caller_ids "${uid}" "${gid}"')
        for mutation in ("umount", "chattr", "mkdir", "update_fstab", "mount "):
            if mutation in body:
                self.assertLess(verify, body.index(mutation), msg=f"{mutation} runs before caller verification")


if __name__ == "__main__":
    unittest.main()
