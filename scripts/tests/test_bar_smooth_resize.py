"""Regression tests for smooth VSync-paced taskbar edge-drag resizing."""

import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PKGBUILD_PATH = REPO_ROOT / "packages/sfwbar/PKGBUILD"
PATCH_PATH = REPO_ROOT / "packages/sfwbar/bar-smooth-resize.patch"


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


class BarSmoothResizeTests(unittest.TestCase):
    def test_patch_wired_and_checksum_matches_pkgbuild(self) -> None:
        pkgbuild = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("'bar-smooth-resize.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/bar-smooth-resize.patch"',
            pkgbuild,
        )
        self.assertIn("./bar-resize-test", pkgbuild)
        digest = hashlib.sha256(PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_contains_smooth_resize_primitives(self) -> None:
        patch = PATCH_PATH.read_text(encoding="utf-8")
        # Frame-clock tick pacing + wire-ordered Wayland motion + post-commit sync
        self.assertIn("gtk_widget_add_tick_callback", patch)
        self.assertIn('g_signal_connect_after(clock, "after-paint"', patch)
        self.assertIn("bar_resize_on_wl_motion(", patch)
        self.assertIn("bar_resize_state_sync_done(", patch)
        # Direct size requests honoring full 28..96px range + zero CSS reload mid-drag
        self.assertIn("bar_compute_target_thickness(", patch)
        self.assertIn("scale_image_set_live_resize(", patch)
        self.assertIn("scale_image_set_live_size(", patch)
        self.assertIn("CAIRO_FILTER_BILINEAR", patch)
        # Synchronous square taskbar buttons + deferred minimize rects + frozen exclusive zone
        self.assertIn("taskbar_button_sync_square_for_thickness(", patch)
        self.assertIn("bar_is_resizing(", patch)
        self.assertIn("bar_resize_freeze_all(", patch)
        self.assertIn("bar_resize_unfreeze_all(", patch)

    def test_c_unit_test_compiles_and_passes(self) -> None:
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            self.skipTest("cc or pkg-config not installed")
        patch_text = PATCH_PATH.read_text(encoding="utf-8")
        header_src = extract_added_file(patch_text, "src/gui/bar-resize.h")
        test_src = extract_added_file(patch_text, "bar-resize-test.c")
        cflags = subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True
        ).split()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/gui").mkdir(parents=True)
            (root / "src/gui/bar-resize.h").write_text(header_src, encoding="utf-8")
            test_c = root / "bar-resize-test.c"
            test_c.write_text(test_src, encoding="utf-8")
            binary = root / "bar-resize-test"
            subprocess.run(
                ["cc", "-Wall", "-Wextra", "-Werror", str(test_c), "-o", str(binary), *cflags, "-lm"],
                cwd=root,
                check=True,
            )
            subprocess.run([str(binary)], cwd=root, check=True)


if __name__ == "__main__":
    unittest.main()
