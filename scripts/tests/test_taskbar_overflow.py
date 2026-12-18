"""Regression tests for taskbar screen-bounds clamping and extruded overflow."""

import configparser
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PKGBUILD_PATH = REPO_ROOT / "packages/sfwbar/PKGBUILD"
PATCH_PATH = REPO_ROOT / "packages/sfwbar/taskbar-overflow.patch"
INSTANT_RMB_PATCH_PATH = REPO_ROOT / "packages/sfwbar/overflow-instant-context-menu.patch"
WAYFIRE_INI_PATH = REPO_ROOT / "configs/skel/.config/wayfire.ini"
SFWBAR_CONFIG_PATH = REPO_ROOT / "configs/skel/.config/sfwbar/sfwbar.config"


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


class TaskbarOverflowTests(unittest.TestCase):
    def test_patch_wired_and_checksum_matches_pkgbuild(self) -> None:
        pkgbuild = PKGBUILD_PATH.read_text(encoding="utf-8")
        self.assertIn("'taskbar-overflow.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/taskbar-overflow.patch"',
            pkgbuild,
        )
        self.assertIn("./taskbar-overflow-test", pkgbuild)
        digest = hashlib.sha256(PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{digest}'", pkgbuild)
        self.assertIn("'overflow-instant-context-menu.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/overflow-instant-context-menu.patch"',
            pkgbuild,
        )
        rmb_digest = hashlib.sha256(INSTANT_RMB_PATCH_PATH.read_bytes()).hexdigest()
        self.assertIn(f"'{rmb_digest}'", pkgbuild)

    def test_instant_context_menu_patch_guards_grab_leave_and_avoids_glycin(self) -> None:
        patch = INSTANT_RMB_PATCH_PATH.read_text(encoding="utf-8")
        # Never strip layer-shell keyboard interactivity on grab-induced leave or active popup
        self.assertIn("GDK_CROSSING_GRAB", patch)
        self.assertIn("GDK_CROSSING_GTK_GRAB", patch)
        self.assertIn("if(!window_ref_check(self))", patch)
        # Keep press-opened overflow menu open across the opening button-3 release
        self.assertIn("kanso-rmb-opened-on-press", patch)
        # Use symbolic settings icon in BARMENU_MODE_OVERFLOW (avoids synchronous glycin spawn)
        self.assertIn('"preferences-system-symbolic"', patch)
        self.assertIn("barmenu_wl_flush();", patch)
        # Eliminate 2 blank dead frames on unmapped extrude open
        self.assertIn("KANSO_EXTRUDE_FRAME_US", patch)
        # Forward screen-edge right-clicks beside '⋯' directly to the overflow quick menu
        self.assertIn("bar_event_hits_overflow_edge", patch)
        self.assertIn("taskbar_overflow_handle_rmb_press", patch)

    def test_patch_contains_bar_clamp_tray_protection_and_extruded_overflow(self) -> None:
        patch = PATCH_PATH.read_text(encoding="utf-8")
        # Layer 1: cross-axis GtkRevealer clamp & Tray always reserves space
        self.assertIn("bar_sync_revealer_transition", patch)
        self.assertIn("GTK_REVEALER_TRANSITION_TYPE_SLIDE_LEFT", patch)
        self.assertIn("GTK_REVEALER_TRANSITION_TYPE_SLIDE_UP", patch)
        self.assertIn("FLOW_GRID_CLASS(kclass)->limit = FALSE;", patch)
        # Layer 2: dual-pool (tray-first default / apps-first option) smooth extruded overflow
        self.assertIn('"kanso-extruded-overflow"', patch)
        self.assertIn('"kanso-overflow-backdrop"', patch)
        self.assertIn("taskbar_overflow_compute_plan", patch)
        self.assertIn("taskbar_overflow_compute_dual_plan", patch)
        self.assertIn("TASKBAR_OVERFLOW_MODE_TRAY", patch)
        self.assertIn("TASKBAR_OVERFLOW_MODE_APPS", patch)
        self.assertIn("BAR_OVERFLOW", patch)
        self.assertIn("bar_set_overflow_mode_all", patch)
        self.assertIn("barmenu_popup_overflow", patch)
        self.assertIn('"Hide on overflow"', patch)
        self.assertIn("taskbar_overflow_ensure_button_attached", patch)
        self.assertIn("grid_insert_after", patch)
        self.assertIn("taskbar_overflow_icon_draw_cb", patch)
        self.assertIn("GTK_LAYER_SHELL_KEYBOARD_MODE_EXCLUSIVE", patch)
        self.assertIn("bar_set_outline_gap(ov->bar, ov->win", patch)
        # Single-surface popover: never reintroduce GtkScrolledWindow sub-GdkWindow inside overflow
        # and never call css_widget_cascade(ov->win, ...) which prematurely shows hidden children
        overflow_c = extract_added_file(patch, "src/gui/taskbaroverflow.c")
        self.assertNotIn("gtk_scrolled_window_new", overflow_c)
        self.assertNotIn("css_widget_cascade(ov->win", overflow_c)
        self.assertIn("ov->applied_valid", overflow_c)
        self.assertIn(".ov-hidden", overflow_c)

    def test_default_sfwbar_config_sets_tray_overflow_mode(self) -> None:
        cfg = SFWBAR_CONFIG_PATH.read_text(encoding="utf-8")
        self.assertIn('  overflow = "tray"\n', cfg)

    def test_wayfire_ini_excludes_overflow_overlays_from_decor_blur_and_fade(self) -> None:
        wf = configparser.ConfigParser(interpolation=None, strict=False)
        wf.read_string(WAYFIRE_INI_PATH.read_text(encoding="utf-8"))
        blur = wf["blur"]["blur_by_default"]
        ignore = wf["pixdecor"]["ignore_views"]
        fade = wf["animate"]["fade_enabled_for"]
        self.assertIn('!(app_id is "kanso-overflow-backdrop")', blur)
        for app_id in ("kanso-extruded-overflow", "kanso-overflow-backdrop"):
            self.assertIn(f'app_id is "{app_id}"', ignore)
            self.assertIn(f'!(app_id is "{app_id}")', fade)

    def test_c_unit_test_compiles_and_passes(self) -> None:
        if not shutil.which("cc") or not shutil.which("pkg-config"):
            self.skipTest("cc or pkg-config not installed")
        patch_text = PATCH_PATH.read_text(encoding="utf-8")
        header_src = extract_added_file(patch_text, "src/gui/taskbar-overflow-math.h")
        test_src = extract_added_file(patch_text, "taskbar-overflow-test.c")
        cflags = subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True
        ).split()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src/gui").mkdir(parents=True)
            (root / "src/gui/taskbar-overflow-math.h").write_text(
                header_src, encoding="utf-8"
            )
            test_c = root / "taskbar-overflow-test.c"
            test_c.write_text(test_src, encoding="utf-8")
            binary = root / "taskbar-overflow-test"
            subprocess.run(
                ["cc", "-Wall", "-Werror", f"-I{root}", str(test_c), "-o", str(binary), *cflags],
                check=True,
            )
            res = subprocess.run([str(binary)], check=True, capture_output=True, text=True)
            self.assertIn("all assertions passed", res.stdout)


if __name__ == "__main__":
    unittest.main()
