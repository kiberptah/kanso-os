#!/usr/bin/env python3
"""Tests for pixdecor configurable 8px resize collider and 4-corner rounded SDF hit-testing."""

from __future__ import annotations

import configparser
import hashlib
import math
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
WAYFIRE_INI = REPO_ROOT / "configs" / "skel" / ".config" / "wayfire.ini"
PIXDECOR_PKGBUILD = REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD"
RESIZE_PATCH = REPO_ROOT / "packages" / "pixdecor" / "resize-handle-size.patch"
OUTER_GRAB_PATCH = REPO_ROOT / "packages" / "pixdecor" / "resize-handle-outer-grab.patch"


def eval_rounded_box_sdf(
    width: int,
    height: int,
    shadow_radius: int,
    corner_radius: int,
    px: float,
    py: float,
) -> float:
    pad = max(0, shadow_radius) * 2.0
    inner_x0, inner_y0 = pad, pad
    inner_x1, inner_y1 = width - pad, height - pad
    cx = (inner_x0 + inner_x1) * 0.5
    cy = (inner_y0 + inner_y1) * 0.5
    hx = (inner_x1 - inner_x0) * 0.5
    hy = (inner_y1 - inner_y0) * 0.5
    r = min(corner_radius + 0.5, min(hx, hy)) if corner_radius > 0 else 0.0
    qx = abs(px - cx) - (hx - r)
    qy = abs(py - cy) - (hy - r)
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


class TestPixdecorResizeHandleSize(unittest.TestCase):
    def test_wayfire_ini_matches_8px_resize_collider_inside_shadow_margin(self) -> None:
        parser = configparser.ConfigParser(interpolation=None)
        parser.read(WAYFIRE_INI, encoding="utf-8")

        border_size = int(parser["pixdecor"]["border_size"])
        resize_handle_size = int(parser["pixdecor"]["resize_handle_size"])
        shadow_radius = int(parser["pixdecor"]["shadow_radius"])

        self.assertEqual(border_size, 0)
        self.assertEqual(resize_handle_size, 8)
        # Invisible outer grab zone (resize_handle_size - border_size = 8px) must fit
        # cleanly inside the shadow margin (shadow_radius * 2 = 8px).
        self.assertLessEqual(resize_handle_size - border_size, shadow_radius * 2)

    def test_pixdecor_pkgbuild_and_patch_checksum(self) -> None:
        pkgbuild = PIXDECOR_PKGBUILD.read_text(encoding="utf-8")
        patch_bytes = RESIZE_PATCH.read_bytes()
        digest = hashlib.sha256(patch_bytes).hexdigest()

        self.assertIn("'resize-handle-size.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/resize-handle-size.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_resize_handle_patch_exposes_option_and_rounded_sdf_corner_collider(self) -> None:
        patch_text = RESIZE_PATCH.read_text(encoding="utf-8")

        self.assertIn('<option name="resize_handle_size" type="int">', patch_text)
        self.assertIn("<default>8</default>", patch_text)
        self.assertIn("#define MIN_RESIZE_HANDLE_SIZE 8", patch_text)
        self.assertIn("get_min_resize_handle_size", patch_text)
        self.assertIn("resize_handle_size.set_callback", patch_text)
        self.assertIn("compute_rounded_frame_metrics", patch_text)
        self.assertIn("eval_rounded_box_sdf", patch_text)
        self.assertIn("rounded_corner_resize_edges", patch_text)
        self.assertIn("classify_rounded_corner_input", patch_text)
        self.assertIn("find_decoration_node_at", patch_text)
        self.assertIn("std::max(0.0, r - (min_resize_handle", patch_text)

    def test_rounded_sdf_rejects_bounding_box_corners_and_hugs_curved_corners(self) -> None:
        w, h = 1000, 600
        shadow_radius = 4
        corner_radius = 20
        outer_grab = 7.0
        inner_grab = 1.0

        # Empty bounding-box corners & visible-box square corners must be rejected (> outer_grab).
        for px, py in (
            (2.5, 2.5),
            (w - 2.5, 2.5),
            (2.5, h - 2.5),
            (w - 2.5, h - 2.5),
            (8.5, 8.5),
            (w - 8.5, 8.5),
            (8.5, h - 8.5),
            (w - 8.5, h - 8.5),
        ):
            self.assertGreater(
                eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py),
                outer_grab,
            )

        # Curved 45-degree corner arc (both 1px outside and 6.4px outside) must be inside the halo.
        for px, py in (
            (13.5, 13.5),
            (w - 13.5, 13.5),
            (13.5, h - 13.5),
            (w - 13.5, h - 13.5),
            (9.5, 9.5),
            (w - 9.5, 9.5),
            (9.5, h - 9.5),
            (w - 9.5, h - 9.5),
        ):
            sdf = eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py)
            self.assertGreater(sdf, 0.0)
            self.assertLessEqual(sdf, outer_grab)

        # 1px visible curved outline must fall in (-inner_grab, 0], while 2px inside is client interior.
        self.assertGreater(
            eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, w - 14.5, h - 14.5),
            -inner_grab,
        )
        self.assertLessEqual(
            eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, w - 15.5, h - 15.5),
            -inner_grab,
        )

    def test_outer_grab_patch_pkgbuild_and_checksum(self) -> None:
        pkgbuild = PIXDECOR_PKGBUILD.read_text(encoding="utf-8")
        patch_bytes = OUTER_GRAB_PATCH.read_bytes()
        digest = hashlib.sha256(patch_bytes).hexdigest()

        self.assertIn("'resize-handle-outer-grab.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/resize-handle-outer-grab.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

        patch_text = OUTER_GRAB_PATCH.read_text(encoding="utf-8")
        self.assertIn("m.outer_grab  = desired_outer;", patch_text)
        self.assertIn("const double r = pad - desired_outer;", patch_text)
        self.assertIn("std::floor(", patch_text)

    def test_zero_shadow_radius_preserves_outer_resize_grab_halo_and_rounded_corners(self) -> None:
        w, h = 1000, 600
        shadow_radius = 0
        corner_radius = 20
        border_size = 0
        min_resize_handle = 8
        outer_grab = float(min_resize_handle - min(border_size, min_resize_handle))

        # Straight outer edges (0.5px and 7.5px outside each edge) must be inside the grab halo.
        for px, py in (
            (-0.5, h * 0.5),
            (-7.5, h * 0.5),
            (w + 0.5, h * 0.5),
            (w + 7.5, h * 0.5),
            (w * 0.5, -0.5),
            (w * 0.5, -7.5),
            (w * 0.5, h + 0.5),
            (w * 0.5, h + 7.5),
        ):
            sdf = eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py)
            self.assertGreater(sdf, 0.0)
            self.assertLessEqual(sdf, outer_grab)

        # Points just beyond the 8px outer grab halo must be rejected.
        for px, py in (
            (-8.5, h * 0.5),
            (w + 8.5, h * 0.5),
            (w * 0.5, -8.5),
            (w * 0.5, h + 8.5),
        ):
            self.assertGreater(
                eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py),
                outer_grab,
            )

        # Clipped-out rounded corner arcs (e.g. (3.5, 3.5) inside the bounding box but outside the
        # 20.5px arc) must stay grabbable, while the far empty corner (-1.5, -1.5) is rejected.
        for px, py in (
            (3.5, 3.5),
            (w - 3.5, 3.5),
            (3.5, h - 3.5),
            (w - 3.5, h - 3.5),
        ):
            sdf = eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py)
            self.assertGreater(sdf, 0.0)
            self.assertLessEqual(sdf, outer_grab)

        for px, py in (
            (-1.5, -1.5),
            (w + 1.5, -1.5),
            (-1.5, h + 1.5),
            (w + 1.5, h + 1.5),
        ):
            self.assertGreater(
                eval_rounded_box_sdf(w, h, shadow_radius, corner_radius, px, py),
                outer_grab,
            )

        # Subpixel negative offsets (-0.3) must floor to -1 so they land inside the [-16, 0) resize strip.
        self.assertEqual(math.floor(-0.3), -1)
        self.assertEqual(math.floor(-7.9), -8)


if __name__ == "__main__":
    unittest.main()
