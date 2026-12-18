"""Regression tests for taskbar hover window preview stability and sizing."""

import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PKGBUILD_PATH = REPO_ROOT / "packages/sfwbar/PKGBUILD"
PATCH_PATH = REPO_ROOT / "packages/sfwbar/preview-hover-stability.patch"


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


class PreviewHoverStabilityTests(unittest.TestCase):
    def test_patch_wired_and_checksum_matches_pkgbuild(self) -> None:
        pkgbuild = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("'preview-hover-stability.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/preview-hover-stability.patch"',
            pkgbuild,
        )
        self.assertIn("./winpreview-hover-test", pkgbuild)
        digest = hashlib.sha256(PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_contains_resize_bridge_and_sizing_fixes(self) -> None:
        patch = PATCH_PATH.read_text(encoding="utf-8")
        # Unlocked inner-edge resize handle hover bridge
        self.assertIn("bar_is_pointer_in_resize_handle(", patch)
        self.assertIn("winpreview_resize_bridge_motion(", patch)
        self.assertIn("winpreview_resize_bridge_leave(", patch)
        self.assertIn("winpreview_point_in_bridge_corridor(", patch)
        self.assertIn("winpreview_should_bridge_resize_leave(", patch)
        self.assertIn("winpreview_should_adopt_resize_bridge(", patch)
        # Exact layer-shell sizing before map + fresh bar outline gap + manual CSS visibility
        self.assertIn("gtk_widget_get_preferred_size(preview_win, NULL, &pop_req);", patch)
        self.assertIn("gtk_window_resize(GTK_WINDOW(preview_win), pop_w, pop_h);", patch)
        self.assertIn("gdk_window_resize(gwin, pop_w, pop_h);", patch)
        self.assertIn("winpreview_update_bar_gap(0, 0);", patch)
        self.assertIn("kanso-manual-visibility", patch)

    def test_c_unit_test_compiles_and_passes(self) -> None:
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            self.skipTest("cc or pkg-config not installed")
        patch_text = PATCH_PATH.read_text(encoding="utf-8")
        header_src = extract_added_file(patch_text, "src/gui/winpreview-hover.h")
        test_src = extract_added_file(patch_text, "winpreview-hover-test.c")
        cflags = subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True
        ).split()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/gui").mkdir(parents=True)
            (root / "src/gui/winpreview-hover.h").write_text(
                header_src, encoding="utf-8"
            )
            test_c = root / "winpreview-hover-test.c"
            test_c.write_text(test_src, encoding="utf-8")
            binary = root / "winpreview-hover-test"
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
