#!/usr/bin/env python3
"""Behavioral tests for calamares/jobs/cleanup-live.sh with stub pacman/systemctl and a temp root."""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
CLEANUP = REPO_ROOT / "calamares" / "jobs" / "cleanup-live.sh"

_STUB_PACMAN = textwrap.dedent(
    """\
    #!/usr/bin/env python3
    import json, os, sys

    state_path = os.environ["STUB_PACMAN_STATE"]
    with open(state_path, encoding="utf-8") as fh:
        state = json.load(fh)
    args = sys.argv[1:]
    with open(os.environ["STUB_CALL_LOG"], "a", encoding="utf-8") as fh:
        fh.write("pacman " + " ".join(args) + "\\n")

    installed = state["installed"]
    flags = [a for a in args if a.startswith("-")]
    targets = [a for a in args if not a.startswith("-")]

    def save():
        with open(state_path, "w", encoding="utf-8") as fh:
            json.dump(state, fh)

    if flags == ["-Q"]:
        missing = [t for t in targets if t not in installed]
        for t in missing:
            print(f"error: package '{t}' was not found", file=sys.stderr)
        sys.exit(1 if missing else 0)
    if flags == ["-Qtdq"]:
        orphans = [p for p in state.get("orphans", []) if p in installed]
        if orphans:
            print("\\n".join(orphans))
        sys.exit(0 if orphans else 1)
    if flags and flags[0] in ("-Rns", "-Rs"):
        if "--print" in flags and ("n" in flags[0] or "--nosave" in flags):
            print("error: invalid option: '--nosave' and '--print' may not be used together", file=sys.stderr)
            sys.exit(1)
        for t in targets:
            if t not in installed:
                print(f"error: target not found: {t}", file=sys.stderr)
                sys.exit(1)
        blocked = [(t, state.get("blocked", {})[t]) for t in targets if t in state.get("blocked", {})]
        if blocked:
            print("checking dependencies...", file=sys.stderr)
            print("error: failed to prepare transaction (could not satisfy dependencies)", file=sys.stderr)
            for t, by in blocked:
                print(f":: removing {t} breaks dependency '{t}' required by {by}", file=sys.stderr)
            sys.exit(1)
        removed = list(targets)
        for t in targets:
            removed += [d for d in state.get("removes_with", {}).get(t, []) if d in installed]
        if "--print" in flags:
            print("\\n".join(f"{p}-1.0-1" for p in removed))
            sys.exit(0)
        if any(t in state.get("fail_remove", []) for t in targets):
            print("error: failed to commit transaction (hook failed)", file=sys.stderr)
            sys.exit(1)
        state["installed"] = [p for p in installed if p not in removed]
        save()
        print("removing " + " ".join(removed))
        sys.exit(0)
    print(f"stub pacman: unsupported args {args}", file=sys.stderr)
    sys.exit(2)
    """
)

_STUB_SYSTEMCTL = textwrap.dedent(
    """\
    #!/usr/bin/env bash
    printf 'systemctl %s\\n' "$*" >> "${STUB_CALL_LOG}"
    exit 0
    """
)


def _write_exec(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


@unittest.skipUnless(shutil.which("bash") and shutil.which("sed"), "bash/sed required")
class TestCleanupLive(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)
        self.root = self.tmp / "target"
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.state = self.tmp / "pacman-state.json"
        self.calls = self.tmp / "calls.log"
        self.calls.write_text("", encoding="utf-8")
        _write_exec(self.bin / "pacman", _STUB_PACMAN)
        _write_exec(self.bin / "systemctl", _STUB_SYSTEMCTL)

        text = CLEANUP.read_text(encoding="utf-8")
        live_paths = re.findall(r"(?m)^    (/\S+)$", text)
        self.assertEqual(len(live_paths), 10, msg=live_paths)
        rewritten = re.sub(r"(?m)^    (/\S+)$", lambda m: f"    {self.root}{m.group(1)}", text)
        # Every rm must go through the (rewritten) LIVE_ONLY_PATHS array, never a literal system path.
        for line in rewritten.splitlines():
            if re.match(r"\s*rm\s", line):
                self.assertEqual(line.strip(), 'rm -rf -- "${LIVE_ONLY_PATHS[@]}"')
        self.script = self.tmp / "cleanup-live.sh"
        self.script.write_text(rewritten, encoding="utf-8")

        self.live_paths = [self.root / p.lstrip("/") for p in live_paths]
        for path in self.live_paths:
            if path.suffix in (".conf", ".desktop", ".policy") or path.parent.name == "bin":
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("live\n", encoding="utf-8")
            else:
                (path / "sub").mkdir(parents=True, exist_ok=True)
                (path / "sub" / "file").write_text("live\n", encoding="utf-8")
        self.keep = self.root / "etc" / "keep.conf"
        self.keep.write_text("keep\n", encoding="utf-8")

    def _write_state(self, **state: object) -> None:
        self.state.write_text(json.dumps(state), encoding="utf-8")

    def _installed(self) -> list[str]:
        return json.loads(self.state.read_text(encoding="utf-8"))["installed"]

    def _run(self) -> subprocess.CompletedProcess[str]:
        env = {
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "STUB_PACMAN_STATE": str(self.state),
            "STUB_CALL_LOG": str(self.calls),
            "LC_ALL": "C",
        }
        return subprocess.run(
            ["bash", str(self.script)], capture_output=True, text=True, env=env, check=False, timeout=30
        )

    def _call_lines(self) -> list[str]:
        return self.calls.read_text(encoding="utf-8").splitlines()

    def _assert_live_files_removed(self) -> None:
        for path in self.live_paths:
            self.assertFalse(path.exists(), msg=f"{path} should be removed")
        self.assertTrue(self.keep.exists())

    def test_normal_purge_removes_installer_live_packages_orphans_and_files(self) -> None:
        self._write_state(
            installed=["base", "calamares", "kpmcore", "kcoreaddons", "qt6-base", "gptfdisk", "syslinux", "ckbcomp"],
            removes_with={"kpmcore": ["kcoreaddons", "qt6-base"]},
            orphans=["ckbcomp"],
        )
        proc = self._run()
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertEqual(self._installed(), ["base"])
        calls = self._call_lines()
        dry = calls.index("pacman -Rs --print --noconfirm calamares kpmcore")
        real = calls.index("pacman -Rns --noconfirm calamares kpmcore")
        self.assertLess(dry, real)
        self.assertIn("pacman -Rns --noconfirm gptfdisk", calls)
        self.assertIn("pacman -Rns --noconfirm syslinux", calls)
        self.assertIn("pacman -Rns --noconfirm ckbcomp", calls)
        self.assertIn("systemctl disable sshd.service", calls)
        self._assert_live_files_removed()
        self.assertIn("Live-only cleanup complete.", proc.stdout)
        self.assertNotIn("WARNING", proc.stderr)

    def test_optional_package_removal_failure_is_tolerated(self) -> None:
        self._write_state(
            installed=["base", "calamares", "kpmcore", "gptfdisk", "xorg-xhost", "kanso-disks"],
            blocked={"gptfdisk": "kanso-disks"},
        )
        proc = self._run()
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertEqual(sorted(self._installed()), ["base", "gptfdisk", "kanso-disks"])
        self.assertIn("could not remove live-only package 'gptfdisk'", proc.stderr)
        self.assertIn("required by kanso-disks", proc.stderr)
        self.assertIn("pacman -Rns --noconfirm xorg-xhost", self._call_lines())
        self._assert_live_files_removed()
        self.assertIn("Live-only cleanup complete.", proc.stdout)

    def test_calamares_still_installed_fails_with_actionable_message(self) -> None:
        self._write_state(
            installed=["base", "calamares", "kpmcore", "syslinux", "kanso-bad"],
            blocked={"calamares": "kanso-bad"},
        )
        proc = self._run()
        self.assertNotEqual(proc.returncode, 0)
        # Precise dry-run diagnostic, and no real (non --print) removal attempt of the blocked set.
        self.assertIn("dry run 'pacman -Rs --print calamares kpmcore' failed", proc.stderr)
        self.assertIn("required by kanso-bad", proc.stderr)
        self.assertNotIn("pacman -Rns --noconfirm calamares kpmcore", self._call_lines())
        self.assertIn("still installed on the target: calamares kpmcore", proc.stderr)
        self.assertIn("pacman -Qi calamares kpmcore", proc.stderr)
        self.assertIn("pacman -Rs --print calamares kpmcore", proc.stderr)
        self.assertIn("calamares", self._installed())
        # Best-effort work still ran before the invariant check failed.
        self.assertNotIn("syslinux", self._installed())
        self._assert_live_files_removed()
        self.assertNotIn("Live-only cleanup complete.", proc.stdout)

    def test_real_removal_failure_after_dry_run_still_fails_invariant(self) -> None:
        self._write_state(installed=["base", "calamares", "kpmcore"], fail_remove=["calamares"])
        proc = self._run()
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("failed after a successful dry run", proc.stderr)
        self.assertIn("hook failed", proc.stderr)
        self.assertIn("still installed on the target: calamares kpmcore", proc.stderr)

    def test_rerun_without_live_packages_is_idempotent(self) -> None:
        self._write_state(installed=["base"])
        proc = self._run()
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        self.assertFalse(any(" -Rns" in line for line in self._call_lines()))
        proc2 = self._run()
        self.assertEqual(proc2.returncode, 0, msg=proc2.stderr)
        self._assert_live_files_removed()

    def test_script_header_and_strict_mode(self) -> None:
        lines = CLEANUP.read_text(encoding="utf-8").splitlines()
        self.assertEqual(lines[0], "#!/usr/bin/env bash")
        self.assertEqual(lines[1], "set -euo pipefail")
        self.assertTrue(os.access(CLEANUP, os.X_OK))


if __name__ == "__main__":
    unittest.main()
