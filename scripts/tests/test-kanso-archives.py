#!/usr/bin/env python3
"""Exercise the installed CLI or a supplied build with independent readers."""
import io
import random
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
    # Patch equal-length ASCII placeholders in both ZIP headers to keep
    # the UTF-8 flag clear, as some Windows and macOS writers do.
    mixed = root / "mixed.zip"
    with zipfile.ZipFile(mixed, "w") as z:
        z.writestr("audio/Skogafoss.wav", b"water")
        z.writestr("audio/---.wav", b"coins")
    mixed.write_bytes(mixed.read_bytes()
                      .replace(b"Skogafoss", "Skógafoss".encode("cp437"))
                      .replace(b"---.wav", "–.wav".encode()))
    names = run("--list", mixed).decode().splitlines()
    assert "audio/Skógafoss.wav" in names and "audio/–.wav" in names
    run("--extract", output, mixed)
    assert (output / "audio/Skógafoss.wav").read_bytes() == b"water"
    assert (output / "audio/–.wav").read_bytes() == b"coins"
    shutil.rmtree(output / "audio")
    mixed.write_bytes(mixed.read_bytes().replace(b"audio/", b"../xx/"))
    run("--extract", output, mixed, ok=False)
    assert not list(output.iterdir())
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
    # A selected file inside a solid block needs earlier streams but must
    # not materialize them or any later streams.
    solid = root / "solid.7z"
    members = [root / f"solid-{n}.txt" for n in range(3)]
    for n, member in enumerate(members):
        member.write_bytes(bytes([n]) * 32768)
    external("7z", "a", "-ms=on", solid, *members)
    run("--extract-selected", output, solid, members[1].name)
    assert list((output / "solid").iterdir()) == [output / "solid" / members[1].name]
    assert (output / "solid" / members[1].name).read_bytes() == members[1].read_bytes()
    shutil.rmtree(output / "solid")
    # Native numbered sets, conventional Info-ZIP and independently split 7z.
    volume_input = root / "volume.bin"
    volume_input.write_bytes(random.Random(7).randbytes(2 * 1024 * 1024 + 4096))
    for ext in ("zip", "7z"):
        parts = root / f"new.{ext}.parts"
        run("--volume-mib", "1", "--create", root / f"new.{ext}", volume_input)
        first = parts / f"new.{ext}.001"
        assert len(list(parts.iterdir())) >= 3
        external("7z", "t", first)
        incoming = root / f"parts.{ext}"
        external("7z", "a", "-mx0", "-v512k", incoming, volume_input)
        volumes = sorted(root.glob(f"parts.{ext}.*"))
        assert len(volumes) >= 2
        run("--extract", output, *reversed(volumes))
        assert (output / "parts/volume.bin").read_bytes() == volume_input.read_bytes()
        shutil.rmtree(output / "parts")
        assert not list(output.iterdir()), "the same set was extracted twice"
        volumes[1].unlink()
        run("--test", volumes[0], ok=False)
    external("zip", "-q", "-0", "-j", "-s", "256k", root / "spanned.zip", volume_input)
    run("--extract", output, root / "spanned.z02")
    assert (output / "spanned/volume.bin").read_bytes() == volume_input.read_bytes()
    shutil.rmtree(output / "spanned")
    (root / "spanned.z02").unlink()
    run("--extract", output, root / "spanned.zip", ok=False)
    assert not list(output.iterdir())
    # GNU tar encodes a hole without allocating 65 GiB of storage.
    sparse = root / "sparse"
    with sparse.open("wb") as file:
        file.truncate(65 << 30)
    large = root / "large.tar"
    external("tar", "-cSf", large, "-C", root, "sparse")
    assert run("--list", large).strip() == b"sparse"
    run("--test", large)
    run("--limit-gib", "60", "--test", large, ok=False)
    run("--limit-gib", "66", "--test", large)
    run("--limit-gib", "0", "--test", large, ok=False)
    if shutil.disk_usage(output).free < 65 << 30:
        run("--limit-gib", "66", "--extract", output, large, ok=False)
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
