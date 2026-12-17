"""Regression tests for reliable taskbar app icon clicking and preview toggling."""

import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PKGBUILD_PATH = REPO_ROOT / "packages/sfwbar/PKGBUILD"
PATCH_PATH = REPO_ROOT / "packages/sfwbar/taskbar-click-preview-toggle.patch"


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


class TaskbarClickPreviewToggleTests(unittest.TestCase):
    def test_patch_wired_and_checksum_matches_pkgbuild(self) -> None:
        pkgbuild = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("'taskbar-click-preview-toggle.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/taskbar-click-preview-toggle.patch"',
            pkgbuild,
        )
        self.assertIn("./winpreview-click-test", pkgbuild)
        digest = hashlib.sha256(PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_contains_click_toggle_and_reliability_fixes(self) -> None:
        patch = PATCH_PATH.read_text(encoding="utf-8")
        # Multi-window toggle + click-press snapshot + hover suppression
        self.assertIn("winpreview_toggle_for_click(", patch)
        self.assertIn("winpreview_left_button_press(", patch)
        self.assertIn("winpreview_left_button_release(", patch)
        self.assertIn("winpreview_dismiss_for_click(", patch)
        self.assertIn("suppressed_anchor", patch)
        self.assertIn("closing_by_click", patch)
        self.assertIn("reveal_from_click", patch)
        # FlowGrid drag threshold raised and single-item motion drag guarded
        self.assertIn("#define FLOW_GRID_DRAG_THRESHOLD 10.0", patch)
        self.assertIn("flow_grid_motion_can_start_drag(", patch)
        # Same-workspace invalidations must not nuke open previews
        self.assertIn("if(ws_changed)", patch)

    def test_c_unit_test_compiles_and_passes(self) -> None:
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            self.skipTest("cc or pkg-config not installed")
        patch_text = PATCH_PATH.read_text(encoding="utf-8")
        header_src = extract_added_file(patch_text, "src/gui/winpreview-click.h")
        test_src = extract_added_file(patch_text, "winpreview-click-test.c")
        cflags = subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True
        ).split()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/gui").mkdir(parents=True)
            (root / "src/gui/winpreview-click.h").write_text(header_src, encoding="utf-8")
            test_c = root / "winpreview-click-test.c"
            test_c.write_text(test_src, encoding="utf-8")
            binary = root / "winpreview-click-test"
            subprocess.run(
                ["cc", "-Wall", "-Werror", str(test_c), "-o", str(binary), *cflags],
                cwd=root,
                check=True,
            )
            subprocess.run([str(binary)], cwd=root, check=True)


if __name__ == "__main__":
    unittest.main()
