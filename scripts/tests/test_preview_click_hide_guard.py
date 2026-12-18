"""Regression tests for taskbar preview click-to-hide extension grace guard."""

import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PKGBUILD_PATH = REPO_ROOT / "packages/sfwbar/PKGBUILD"
CLICK_PATCH_PATH = REPO_ROOT / "packages/sfwbar/taskbar-click-preview-toggle.patch"
GUARD_PATCH_PATH = REPO_ROOT / "packages/sfwbar/preview-click-hide-guard.patch"


def extract_added_file(patch_text: str, rel_path: str) -> str:
    header = f"diff --git a/{rel_path} b/{rel_path}\n"
    start = patch_text.index(header)
    next_diff = patch_text.find("\ndiff --git ", start + len(header))
    block = patch_text[start:] if next_diff == -1 else patch_text[start:next_diff]
    lines = []
    in_hunk = False
    for line in block.splitlines():
        if line.startswith("@@ "):
            in_hunk = True
            continue
        if in_hunk and line.startswith("+"):
            lines.append(line[1:])
    return "\n".join(lines) + "\n"


class PreviewClickHideGuardTests(unittest.TestCase):
    def test_patch_wired_and_checksum_matches_pkgbuild(self) -> None:
        pkgbuild = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("'preview-click-hide-guard.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/preview-click-hide-guard.patch"',
            pkgbuild,
        )
        self.assertIn("./winpreview-click-guard-test", pkgbuild)
        digest = hashlib.sha256(GUARD_PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_contains_extension_and_grace_guard(self) -> None:
        patch = GUARD_PATCH_PATH.read_text(encoding="utf-8")
        self.assertIn("#define WINPREVIEW_CLICK_HIDE_GUARD_MS 200", patch)
        self.assertIn("preview_opened_manually", patch)
        self.assertIn("winpreview_click_hide_allowed(", patch)
        self.assertIn("winpreview_click_decide_guarded(", patch)
        self.assertIn("winpreview_should_abort_reveal_on_lmb(", patch)
        self.assertIn("winpreview_mark_fully_extended(", patch)
        self.assertIn("winpreview_can_hide_on_click_for(", patch)

    def test_c_unit_test_compiles_and_passes(self) -> None:
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            self.skipTest("cc or pkg-config not installed")
        click_patch = CLICK_PATCH_PATH.read_text(encoding="utf-8")
        guard_patch = GUARD_PATCH_PATH.read_text(encoding="utf-8")
        click_hdr = extract_added_file(click_patch, "src/gui/winpreview-click.h")
        guard_hdr = extract_added_file(guard_patch, "src/gui/winpreview-click-guard.h")
        test_src = extract_added_file(guard_patch, "winpreview-click-guard-test.c")
        cflags = subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True
        ).split()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/gui").mkdir(parents=True)
            (root / "src/gui/winpreview-click.h").write_text(
                click_hdr, encoding="utf-8"
            )
            (root / "src/gui/winpreview-click-guard.h").write_text(
                guard_hdr, encoding="utf-8"
            )
            test_c = root / "winpreview-click-guard-test.c"
            test_c.write_text(test_src, encoding="utf-8")
            binary = root / "winpreview-click-guard-test"
            subprocess.run(
                [
                    "cc",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    str(test_c),
                    "-o",
                    str(binary),
                    *cflags,
                ],
                cwd=root,
                check=True,
            )
            subprocess.run([str(binary)], cwd=root, check=True)


if __name__ == "__main__":
    unittest.main()
