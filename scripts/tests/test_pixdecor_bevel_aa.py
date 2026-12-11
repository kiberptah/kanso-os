#!/usr/bin/env python3
"""Tests for pixdecor RGSS anti-aliased rounded-corner bevel shader."""

from __future__ import annotations

import hashlib
import math
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PIXDECOR_PKGBUILD = REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD"
SMOOTH_BEVEL_PATCH = REPO_ROOT / "packages" / "pixdecor" / "smooth-rounded-bevel.patch"


def _clamp(x: float, lo: float, hi: float) -> float:
    return max(lo, min(hi, x))


def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = _clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def _sd_rounded_box(px: float, py: float, hx: float, hy: float, r: float) -> float:
    qx = abs(px) - (hx - r)
    qy = abs(py) - (hy - r)
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def _top_bevel_up_factor(px: float, py: float, hx: float, hy: float, r: float) -> float:
    if py >= 0.0:
        return 0.0
    qx = abs(px) - max(hx - r, 0.0)
    qy = abs(py) - max(hy - r, 0.0)
    if qx > 0.0 and qy > 0.0:
        return qy / max(math.hypot(qx, qy), 0.0001)
    return 1.0 if qy > qx else 0.0


def eval_smooth_bevel(
    rel_x: float,
    rel_y: float,
    hx: float,
    hy: float,
    r: float,
    bevel_w: float,
    scale: float,
) -> tuple[float, float]:
    px = 1.0 / max(1.0, scale)
    sub_aa = 0.45 * px
    feather = min(max(bevel_w * 0.65, 0.25 * px), 1.0 * px)
    taps = (
        (-0.125 * px, -0.375 * px),
        (0.375 * px, -0.125 * px),
        (-0.375 * px, 0.125 * px),
        (0.125 * px, 0.375 * px),
    )
    cov_sum = 0.0
    bev_sum = 0.0
    for ox, oy in taps:
        sx = rel_x + ox
        sy = rel_y + oy
        s = _sd_rounded_box(sx, sy, hx, hy, r)
        cov_sum += 1.0 - _smoothstep(-sub_aa, sub_aa, s)
        up = _top_bevel_up_factor(sx, sy, hx, hy, r)
        if up > 0.001:
            depth = -s
            rad = 1.0 - _smoothstep(bevel_w - feather, bevel_w + feather, depth)
            bev_sum += rad * (up * math.sqrt(up))
    return cov_sum * 0.25, bev_sum * 0.25


class TestPixdecorSmoothBevel(unittest.TestCase):
    def test_pkgbuild_registers_and_applies_smooth_bevel_patch(self) -> None:
        pkgbuild = PIXDECOR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SMOOTH_BEVEL_PATCH.read_bytes()).hexdigest()

        self.assertIn("'smooth-rounded-bevel.patch'", pkgbuild)
        self.assertIn('patch -Np1 -i "${srcdir}/smooth-rounded-bevel.patch"', pkgbuild)
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_patch_uses_rgss_normal_weighted_bevel_without_double_aa(self) -> None:
        patch_text = SMOOTH_BEVEL_PATCH.read_text(encoding="utf-8")

        self.assertIn("top_bevel_up_factor", patch_text)
        self.assertIn("eval_corner_and_bevel_tap", patch_text)
        self.assertIn("vec2(-0.125, -0.375)", patch_text)
        self.assertIn("vec2( 0.375, -0.125)", patch_text)
        self.assertIn("up * sqrt(up)", patch_text)
        # Outer clip must only apply inside the outline when pad_inset > 0.001,
        # never squaring `inside` on bare-outline windows.
        self.assertIn(
            "float outer_clip = (pad_inset > 0.001) ? (1.0 - smoothstep(-sub_aa, sub_aa, s_pad)) : 1.0;",
            patch_text,
        )

    def test_bevel_math_monotonically_tapers_around_corner_with_zero_side_leakage(self) -> None:
        hx, hy, r, bevel_w = 200.0, 150.0, 20.5, 2.0

        # Flat top rim at 0.5px inward has full bevel strength on both 1x and 2x.
        for scale in (1.0, 2.0):
            inside, bev = eval_smooth_bevel(0.0, -hy + 0.5, hx, hy, r, bevel_w, scale)
            self.assertGreater(inside, 0.9)
            self.assertGreater(bev, 0.95)

        # Along the top-right corner arc (0.5px inward), bevel tapers smoothly from top to side.
        arc_vals = []
        for deg in (0, 30, 45, 60, 75, 89):
            rad = math.radians(deg)
            arc_r = r - 0.5
            px = (hx - r) + arc_r * math.sin(rad)
            py = -(hy - r) - arc_r * math.cos(rad)
            _, bev = eval_smooth_bevel(px, py, hx, hy, r, bevel_w, scale=1.0)
            arc_vals.append(bev)
        for a, b in zip(arc_vals, arc_vals[1:]):
            self.assertGreater(a, b)
        self.assertLess(arc_vals[-1], 0.02)

        # Vertical side and bottom edges must have strictly zero bevel leakage.
        for rx, ry in ((hx - 0.5, 0.0), (-hx + 0.5, 0.0), (0.0, hy - 0.5)):
            _, bev = eval_smooth_bevel(rx, ry, hx, hy, r, bevel_w, scale=1.0)
            self.assertEqual(bev, 0.0)

        # On 2x HiDPI, the physical-pixel inner feather stays tighter than 1x
        # so 2.6 logical px inward is already cleanly zero on 2x.
        _, bev_1x_deep = eval_smooth_bevel(0.0, -hy + 2.6, hx, hy, r, bevel_w, scale=1.0)
        _, bev_2x_deep = eval_smooth_bevel(0.0, -hy + 2.6, hx, hy, r, bevel_w, scale=2.0)
        self.assertGreater(bev_1x_deep, 0.05)
        self.assertLess(bev_2x_deep, 0.01)


if __name__ == "__main__":
    unittest.main()
