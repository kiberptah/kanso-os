#!/usr/bin/env python3
"""Run the two ISO paths sequentially on disposable KVM disks, never host devices."""
import argparse
import base64
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIRMWARE = Path("/usr/share/edk2/x64")
BASE = ["qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "host",
        "-display", "none", "-no-reboot", "-vga", "virtio",
        "-drive", f"if=pflash,format=raw,readonly=on,file={FIRMWARE}/OVMF_CODE.4m.fd"]
CASES = [(mode, fs) for mode in ("fresh", "upgrade") for fs in ("btrfs", "luks2")]


def preflight():
    if os.geteuid() == 0:
        raise ValueError("run VMs as the unprivileged build user")
    for tool in ("qemu-img", "mksquashfs", "mkarchiso", "makechrootpkg", "mkarchroot"):
        if not shutil.which(tool):
            raise ValueError(f"missing {tool}, run make release-setup")
    if not (FIRMWARE / "OVMF_VARS.4m.fd").is_file():
        raise ValueError("install edk2-ovmf")
    # Start paused with no guest OS, writable disk, or network.
    subprocess.run(BASE + ["-S", "-nic", "none", "-monitor", "stdio"],
                   input=b"quit\n", stdout=subprocess.DEVNULL, timeout=15, check=True)
    print("KVM and UEFI preflight passed")


def credentials(step, fs, nonce):
    units = {
        "unit-dropin.multi-user.target": "[Unit]\nWants=kanso-qa.service\n",
        "extra-unit.kanso-qa.service": f"""[Unit]
ConditionPathExists=!/etc/initrd-release
Requires=dev-vdb.device
After=dev-vdb.device network-online.target
Wants=network-online.target
[Service]
StandardOutput=tty
StandardError=tty
TTYPath=/dev/ttyS0
ExecStartPre=/usr/bin/mount --mkdir -o ro /dev/vdb /media/kanso-qa
ExecStart=/usr/bin/bash /media/kanso-qa/payload/guest.sh {step} {fs} {nonce}
"""}
    result = []
    for name, data in units.items():
        value = base64.b64encode(data.encode()).decode()
        result += ["-smbios", f"type=11,value=io.systemd.credential.binary:systemd.{name}={value}"]
    return result


def steps(mode):
    return ["install"] + (["upgrade"] if mode == "upgrade" else []) + ["linux", "linux-lts", "recover"]


def run_case(tmp, media, iso, mode, fs, logs):
    with tempfile.TemporaryDirectory(dir=tmp) as directory:
        vm = Path(directory)
        shutil.copyfile(FIRMWARE / "OVMF_VARS.4m.fd", vm / "vars.fd")
        subprocess.run(["qemu-img", "create", "-f", "qcow2", "root.qcow2", "48G"], cwd=vm, check=True)
        (vm / "test.sfs").symlink_to(media)
        (vm / "live.iso").symlink_to(iso)
        for step in steps(mode):
            nonce = secrets.token_hex(16)
            log = logs / f"{mode}-{fs}-{step}.log"
            print(f"Testing {mode}/{fs}/{step} → {log}", flush=True)
            cmd = BASE + ["-m", "6144", "-smp", "4", "-nic", "user,model=virtio-net-pci",
                          "-drive", "if=pflash,format=raw,file=vars.fd",
                          "-drive", "if=virtio,format=qcow2,file=root.qcow2,serial=KANSOQA",
                          "-drive", "if=virtio,format=raw,file=test.sfs,readonly=on",
                          "-serial", "stdio", "-monitor", "none"] + credentials(step, fs, nonce)
            if step == "install":
                cmd += ["-boot", "order=d", "-cdrom", "live.iso"]
            with log.open("wb") as out:
                subprocess.run(cmd, cwd=vm, stdin=subprocess.DEVNULL, stdout=out,
                               stderr=subprocess.STDOUT, check=True, timeout=3600)
            if f"KANSO-PASS {step} {nonce}" not in log.read_text(errors="replace").splitlines():
                raise ValueError(f"missing guest success marker in {log}")


def matrix(args):
    args.logs.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.logs) as directory:
        tmp = Path(directory)
        files = tmp / "payload"
        shutil.copytree(ROOT / "release/vm", files)
        shutil.copyfile(ROOT / "scripts/dep_policy.py", files / "dep_policy.py")
        (files / "pins").write_text(args.pin + "\n" + args.previous_pin + "\n")
        media = tmp / "test.sfs"
        subprocess.run(["mksquashfs", files, args.repo, media, "-noappend", "-no-progress",
                        "-noD", "-noF", "-processors", "2"], check=True)
        for mode, fs in CASES:
            iso = args.previous if mode == "upgrade" else args.iso
            run_case(tmp, media.resolve(), iso.resolve(), mode, fs, args.logs)
    print(json.dumps(CASES))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preflight", action="store_true")
    for key in ("iso", "previous", "repo", "logs"):
        parser.add_argument("--" + key, type=Path)
    parser.add_argument("--pin")
    parser.add_argument("--previous-pin")
    args = parser.parse_args()
    try:
        preflight()
        if not args.preflight:
            if not all(v for k, v in vars(args).items() if k != "preflight"):
                parser.error("supply both ISOs, pins, repo and log directory")
            if not all(p.is_file() for p in (args.iso, args.previous, args.repo / "kanso.db")):
                parser.error("missing ISO or repository database")
            matrix(args)
    except (ValueError, OSError, subprocess.SubprocessError) as exc:
        sys.exit(f"VM gate failed: {exc}")
