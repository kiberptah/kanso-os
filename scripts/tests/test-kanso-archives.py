#!/usr/bin/env python3
"""Exercise the installed CLI or a supplied build with independent readers."""
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

binary = Path(sys.argv[1] if len(sys.argv) > 1 else "/usr/bin/kanso-archives").resolve()


def run(*args, ok=True, password=None):
    command = [binary] + (["--password-stdin"] if password else [])
    result = subprocess.run([*command, *args], capture_output=True, input=password,
                            timeout=45)
    assert (result.returncode == 0) == ok, (args, result.stderr)
    return result.stdout


def external(*args):
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, timeout=45)


def check(root):
    folder = root / "東京 photos"
    folder.mkdir()
    sample = folder / "-image 1"
    payload = bytes(range(256)) * 4096
    sample.write_bytes(payload)
    (folder / "empty").mkdir()
    output = root / "output"
    output.mkdir()
    run("--dry-run", folder)
    for ext in ("zip", "tar", "tar.gz", "tar.xz", "tar.bz2", "tar.zst", "7z"):
        path = root / f"test.{ext}"
        run("--create", path, folder)
        run("--test", path)
        if ext in ("7z", "zip"):
            external("7z", "t", path)
        else:
            assert subprocess.check_output(["bsdtar", "-xOf", path]) == payload
        run("--extract", output, path)
        assert (output / folder.name / sample.name).read_bytes() == payload
        shutil.rmtree(output / folder.name)
    for ext in ("zip", "7z"):
        path = root / f"encrypted.{ext}"
        run("--create", path, folder, password=b"test pass\n")
        external("7z", "t", "-ptest pass", path)
        incoming = root / f"incoming.{ext}"
        external("7z", "a", "-ptest", incoming, sample)
        run("--test", incoming, password=b"test\n")
        run("--extract", output, incoming, password=b"wrong\n", ok=False)
        assert not list(output.iterdir())
    archive = root / "invalid.tar"
    for name, kind in (("../escape", tarfile.REGTYPE), ("/absolute", tarfile.REGTYPE),
                       ("link", tarfile.SYMTYPE), ("hard", tarfile.LNKTYPE),
                       ("pipe", tarfile.FIFOTYPE)):
        with tarfile.open(archive, "w") as tar:
            member = tarfile.TarInfo(name)
            member.type = kind
            member.linkname = "../escape"
            tar.addfile(member, io.BytesIO())
        run("--extract", output, archive, ok=False)
        assert not list(output.iterdir())
    bad = root / "damaged.zip"
    with zipfile.ZipFile(bad, "w") as z:
        z.writestr("image", payload)
    bad.write_bytes(bad.read_bytes().replace(payload, payload[::-1]))
    run("--test", bad, ok=False)
    run("--extract", output, bad, ok=False)
    assert not list(output.iterdir())
    if shutil.which("xorriso"):
        iso = root / "disk.iso"
        external("xorriso", "-as", "mkisofs", "-quiet", "-R", "-o", iso, folder)
        run("--extract", output, iso)
        assert (output / "disk" / sample.name).read_bytes() == payload


with tempfile.TemporaryDirectory() as tmp:
    check(Path(tmp))
print("Archive interoperability, extraction safety and integrity checks passed")
