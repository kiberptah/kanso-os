#!/usr/bin/env python3
"""Regression tests for Kanso OS external drive automounting, Quick Removal, and pinning."""

from __future__ import annotations

import configparser
import importlib.machinery
import importlib.util
import tempfile
import unittest
from pathlib import Path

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

    def test_udev_usb_cache_rule_sets_write_through_unless_disabled(self) -> None:
        text = UDEV_CACHE_RULE.read_text(encoding="utf-8")
        self.assertIn('SUBSYSTEM=="scsi_disk"', text)
        self.assertIn('SUBSYSTEMS=="usb"', text)
        self.assertIn('TEST!="/etc/kanso/storage-quick-removal-off"', text)
        self.assertIn('ATTR{cache_type}="write through"', text)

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
            "50-kanso-usb-storage-cache.rules",
            "lib/kanso-automount",
            "lib/kanso-storage-helper",
            "kanso-automount.service",
        ):
            self.assertIn(needle, pkg)

    def test_storage_helper_has_strict_header_and_safe_mount_flags(self) -> None:
        text = STORAGE_HELPER.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("#!/usr/bin/env bash\nset -euo pipefail\n"))
        self.assertIn("nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev", text)
        self.assertIn("chattr +i", text)
        self.assertIn("chattr -i", text)

    def test_automount_candidate_filtering_and_quick_removal_options(self) -> None:
        mod = _load_automount_module()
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
                ("/org/freedesktop/UDisks2/block_devices/sdb1", "/dev/sdb1", "dirsync,commit=1", False),
                ("/org/freedesktop/UDisks2/block_devices/sdb2", "/dev/sdb2", "", True),
            ],
        )


if __name__ == "__main__":
    unittest.main()
