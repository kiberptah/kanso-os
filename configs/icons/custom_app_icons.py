#!/usr/bin/env python3
"""Programmatic Papirus-compliant custom app icon generator for Kanso OS.

Emits pixel-aligned pure-flat SVGs across all 6 standard Papirus grid sizes
(16, 22, 24, 32, 48, 64) following Papirus DESIGN.md:
- Zero gradients, filters, or clipPaths (pure flat Material Design paths)
- Neutral grey outer folder strictly inside Papirus brightness limits
  (#4f4f4f L* 33.6% .. #e4e4e4 L* 90.6%) for both Dark and Light themes
- Standard Papirus drop shadows (#000000 20%: +1px at 32-64px, +0.5px at 22-24px, none at 16px)
- Standard Papirus top-edge highlights (#ffffff: 1px at 32-64px, 0.5px at 22-24px, none at 16px)

Current redesigned icons:
- `system-file-manager` (1C — Flat Soft Pewter `#969696` / `#6e6e6e` open 3/4 folder
  with classic Papirus Blue `#5294e2`, Green `#79d456`, and Yellow `#fecd38` sheets).
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Sequence

Point = tuple[float, float]

# Canonical Papirus app sizes emitted by build-themes.py
APP_ICON_SIZES: tuple[int, ...] = (16, 22, 24, 32, 48, 64)

# Symlink aliases pointing to system-file-manager.svg in each <size>x<size>/apps directory
FILE_MANAGER_ALIASES: tuple[str, ...] = (
    "org.xfce.thunar",
    "org.xfce.filemanager",
    "thunar",
    "file-manager",
    "dde-file-manager",
)

# Finalized 1C palette (Flat Soft Pewter outer folder + Papirus heritage B/G/Y inner files)
BACK_GREY = "#6e6e6e"
FRONT_GREY = "#969696"
SHEETS_BGY: tuple[str, str, str] = ("#5294e2", "#79d456", "#fecd38")
BACK_HI_OPACITY = 0.15
SHEET_HI_OPACITY = 0.20
FRONT_HI_OPACITY = 0.20


def _fmt(v: float) -> str:
    if abs(v) < 1e-6:
        return "0"
    s = f"{v:.3f}".rstrip("0").rstrip(".")
    return "0" if s == "-0" else s


def _vsub(a: Point, b: Point) -> Point:
    return (a[0] - b[0], a[1] - b[1])


def _vadd(a: Point, b: Point) -> Point:
    return (a[0] + b[0], a[1] + b[1])


def _vmul(a: Point, s: float) -> Point:
    return (a[0] * s, a[1] * s)


def _vlen(a: Point) -> float:
    return math.hypot(a[0], a[1])


def _vunit(a: Point) -> Point:
    length = _vlen(a)
    if length < 1e-9:
        return (0.0, 0.0)
    return (a[0] / length, a[1] / length)


def _corner_angle(p_prev: Point, p_curr: Point, p_next: Point) -> float:
    u_in = _vunit(_vsub(p_curr, p_prev))
    u_out = _vunit(_vsub(p_next, p_curr))
    dot = max(-1.0, min(1.0, (-u_in[0]) * u_out[0] + (-u_in[1]) * u_out[1]))
    return math.acos(dot)


def _corner_fillet(
    p_prev: Point, p_curr: Point, p_next: Point, r: float
) -> tuple[Point, Point, float, int]:
    u_in = _vunit(_vsub(p_curr, p_prev))
    u_out = _vunit(_vsub(p_next, p_curr))
    dot = max(-1.0, min(1.0, (-u_in[0]) * u_out[0] + (-u_in[1]) * u_out[1]))
    theta = math.acos(dot)
    if r <= 1e-6 or abs(theta - math.pi) < 1e-4 or theta < 1e-4:
        return p_curr, p_curr, 0.0, 1
    d = r / math.tan(theta / 2.0)
    max_d = min(_vlen(_vsub(p_curr, p_prev)), _vlen(_vsub(p_next, p_curr))) * 0.48
    if d > max_d:
        r = r * (max_d / d)
        d = max_d
    t1 = _vsub(p_curr, _vmul(u_in, d))
    t2 = _vadd(p_curr, _vmul(u_out, d))
    cross = u_in[0] * u_out[1] - u_in[1] * u_out[0]
    sweep = 1 if cross > 0 else 0
    return t1, t2, r, sweep


def _rounded_polygon_path(pts: Sequence[Point], radii: Sequence[float]) -> str:
    n = len(pts)
    assert len(radii) == n
    fillets = [
        _corner_fillet(pts[(i - 1) % n], pts[i], pts[(i + 1) % n], radii[i])
        for i in range(n)
    ]
    parts: list[str] = [f"M {_fmt(fillets[0][0][0])},{_fmt(fillets[0][0][1])}"]
    for i in range(n):
        t1, t2, r, sw = fillets[i]
        if i > 0:
            parts.append(f"L {_fmt(t1[0])},{_fmt(t1[1])}")
        if r > 1e-5:
            parts.append(f"A {_fmt(r)},{_fmt(r)} 0 0 {sw} {_fmt(t2[0])},{_fmt(t2[1])}")
    parts.append("Z")
    return " ".join(parts)


def _top_edge_highlight_path(
    p_bl: Point,
    p_tl: Point,
    p_tr: Point,
    p_br: Point,
    r_tl: float,
    r_tr: float,
    thickness: float,
) -> str:
    t1_l, t2_l, rl, sw_l = _corner_fillet(p_bl, p_tl, p_tr, r_tl)
    t1_r, t2_r, rr, sw_r = _corner_fillet(p_tl, p_tr, p_br, r_tr)

    def shift_along_edge(p_start: Point, p_end: Point, dy: float) -> Point:
        dx = p_end[0] - p_start[0]
        ey = p_end[1] - p_start[1]
        if abs(ey) < 1e-6:
            return (p_start[0], p_start[1] + dy)
        return (p_start[0] + dx * (dy / ey), p_start[1] + dy)

    p_tl_s = shift_along_edge(p_tl, p_bl, thickness)
    p_tr_s = shift_along_edge(p_tr, p_br, thickness)

    t1_ls, t2_ls, rls, sw_ls = _corner_fillet(p_bl, p_tl_s, p_tr_s, rl)
    t1_rs, t2_rs, rrs, sw_rs = _corner_fillet(p_tl_s, p_tr_s, p_br, rr)

    return " ".join(
        [
            f"M {_fmt(t1_l[0])},{_fmt(t1_l[1])}",
            f"A {_fmt(rl)},{_fmt(rl)} 0 0 {sw_l} {_fmt(t2_l[0])},{_fmt(t2_l[1])}",
            f"L {_fmt(t1_r[0])},{_fmt(t1_r[1])}",
            f"A {_fmt(rr)},{_fmt(rr)} 0 0 {sw_r} {_fmt(t2_r[0])},{_fmt(t2_r[1])}",
            f"L {_fmt(t2_rs[0])},{_fmt(t2_rs[1])}",
            f"A {_fmt(rrs)},{_fmt(rrs)} 0 0 {1 - sw_rs} {_fmt(t1_rs[0])},{_fmt(t1_rs[1])}",
            f"L {_fmt(t2_ls[0])},{_fmt(t2_ls[1])}",
            f"A {_fmt(rls)},{_fmt(rls)} 0 0 {1 - sw_ls} {_fmt(t1_ls[0])},{_fmt(t1_ls[1])}",
            "Z",
        ]
    )


@dataclass(frozen=True)
class _SheetSpec:
    x_tl: float
    x_tr: float
    y_top: float


@dataclass(frozen=True)
class _SizeSpec:
    size: int
    x_left: float
    x_right: float
    y_top: float
    y_bot: float
    x_bl: float
    x_tab_r: float
    x_tab_shoulder: float
    y_back_shoulder: float
    sheets: tuple[_SheetSpec, _SheetSpec, _SheetSpec]
    x_front_tl: float
    y_front_top: float
    r_outer: float
    r_sheet: float
    r_spine: float
    shadow_dy: float
    hi_thick: float
    sheet_shadow_dx: float


_SIZE_SPECS: dict[int, _SizeSpec] = {
    64: _SizeSpec(
        size=64,
        x_left=4,
        x_right=60,
        y_top=10,
        y_bot=54,
        x_bl=9.5,
        x_tab_r=22,
        x_tab_shoulder=25.5,
        y_back_shoulder=15,
        sheets=(
            _SheetSpec(8, 43, 12.5),
            _SheetSpec(12.5, 49, 16),
            _SheetSpec(16.5, 54.5, 19.5),
        ),
        x_front_tl=20,
        y_front_top=23.5,
        r_outer=3.2,
        r_sheet=2.7,
        r_spine=3.2,
        shadow_dy=1.0,
        hi_thick=1.0,
        sheet_shadow_dx=1.2,
    ),
    48: _SizeSpec(
        size=48,
        x_left=4,
        x_right=44,
        y_top=8,
        y_bot=40,
        x_bl=8,
        x_tab_r=17,
        x_tab_shoulder=19.5,
        y_back_shoulder=11.5,
        sheets=(
            _SheetSpec(6.8, 32, 9.8),
            _SheetSpec(10, 36.2, 12.2),
            _SheetSpec(13, 40, 14.8),
        ),
        x_front_tl=15.5,
        y_front_top=17.8,
        r_outer=2.4,
        r_sheet=2.0,
        r_spine=2.4,
        shadow_dy=1.0,
        hi_thick=1.0,
        sheet_shadow_dx=1.0,
    ),
    32: _SizeSpec(
        size=32,
        x_left=2,
        x_right=30,
        y_top=5,
        y_bot=27,
        x_bl=4.8,
        x_tab_r=11,
        x_tab_shoulder=13,
        y_back_shoulder=7.5,
        sheets=(
            _SheetSpec(4.0, 21.5, 6.2),
            _SheetSpec(6.2, 24.5, 8.0),
            _SheetSpec(8.2, 27.2, 9.8),
        ),
        x_front_tl=10,
        y_front_top=12,
        r_outer=1.7,
        r_sheet=1.4,
        r_spine=1.7,
        shadow_dy=1.0,
        hi_thick=1.0,
        sheet_shadow_dx=0.8,
    ),
    24: _SizeSpec(
        size=24,
        x_left=2,
        x_right=22,
        y_top=4,
        y_bot=20,
        x_bl=4,
        x_tab_r=8.5,
        x_tab_shoulder=10,
        y_back_shoulder=6,
        sheets=(
            _SheetSpec(3.4, 16, 5.0),
            _SheetSpec(5.0, 18.2, 6.4),
            _SheetSpec(6.4, 20.1, 7.8),
        ),
        x_front_tl=7.5,
        y_front_top=9.6,
        r_outer=1.2,
        r_sheet=1.0,
        r_spine=1.2,
        shadow_dy=0.5,
        hi_thick=0.5,
        sheet_shadow_dx=0.6,
    ),
    22: _SizeSpec(
        size=22,
        x_left=1,
        x_right=21,
        y_top=3,
        y_bot=19,
        x_bl=3,
        x_tab_r=7.5,
        x_tab_shoulder=9,
        y_back_shoulder=5,
        sheets=(
            _SheetSpec(2.4, 15, 4.0),
            _SheetSpec(4.0, 17.2, 5.4),
            _SheetSpec(5.4, 19.1, 6.8),
        ),
        x_front_tl=6.5,
        y_front_top=8.6,
        r_outer=1.2,
        r_sheet=1.0,
        r_spine=1.2,
        shadow_dy=0.5,
        hi_thick=0.5,
        sheet_shadow_dx=0.6,
    ),
    16: _SizeSpec(
        size=16,
        x_left=0,
        x_right=16,
        y_top=2,
        y_bot=14,
        x_bl=1.6,
        x_tab_r=5.2,
        x_tab_shoulder=6.4,
        y_back_shoulder=3.6,
        sheets=(
            _SheetSpec(1.3, 11.2, 2.9),
            _SheetSpec(2.5, 13.0, 4.0),
            _SheetSpec(3.7, 14.6, 5.1),
        ),
        x_front_tl=4.5,
        y_front_top=6.5,
        r_outer=0.9,
        r_sheet=0.7,
        r_spine=0.9,
        shadow_dy=0.0,
        hi_thick=0.0,
        sheet_shadow_dx=0.45,
    ),
}


def render_file_manager_svg(size: int) -> str:
    """Render the redesigned 1C Flat Soft Pewter file manager SVG at `size` px."""
    if size not in _SIZE_SPECS:
        raise ValueError(f"Unsupported Papirus icon size: {size}")
    s = _SIZE_SPECS[size]
    sc = s.size / 64.0

    # Strict parallelogram parallelism for front flap
    front_dx = s.x_front_tl - s.x_bl
    x_br = s.x_right - front_dx

    # Back folder cover (tucked safely behind first sheet)
    x_back_r = s.sheets[0].x_tr - 4.0 * sc
    back_pts: list[Point] = [
        (s.x_left, s.y_top),
        (s.x_tab_r, s.y_top),
        (s.x_tab_shoulder, s.y_back_shoulder),
        (x_back_r, s.y_back_shoulder),
        (x_back_r, s.y_bot),
        (s.x_bl, s.y_bot),
    ]
    back_radii = [s.r_outer, s.r_outer * 0.9, s.r_outer * 0.6, s.r_sheet, 0.0, s.r_spine]

    # Front cover parallelogram with mathematically unified bottom-left spine tangent
    front_tl = (s.x_front_tl, s.y_front_top)
    front_tr = (s.x_right, s.y_front_top)
    front_br = (x_br, s.y_bot)
    front_bl = (s.x_bl, s.y_bot)

    theta_back_bl = _corner_angle(back_pts[4], back_pts[5], back_pts[0])
    theta_front_bl = _corner_angle(front_br, front_bl, front_tl)
    d_back_bot = s.r_spine / math.tan(theta_back_bl / 2.0)
    r_front_bl = d_back_bot * math.tan(theta_front_bl / 2.0)

    front_pts = [front_tl, front_tr, front_br, front_bl]
    front_radii = [s.r_outer, s.r_outer, s.r_outer, r_front_bl]

    # Three fanned colored inner sheets
    spine_inset_y = max(1.8 * sc, r_front_bl * 0.8)
    sheet_polys: list[tuple[list[Point], list[float], str]] = []
    for idx, (sh, color) in enumerate(zip(s.sheets, SHEETS_BGY)):
        sh_bl = (s.x_bl + (0.9 + 0.25 * idx) * sc, s.y_bot - spine_inset_y)
        sh_br = (sh.x_tr - (5.0 + 1.5 * idx) * sc, s.y_bot - spine_inset_y)
        pts = [(sh.x_tl, sh.y_top), (sh.x_tr, sh.y_top), sh_br, sh_bl]
        sheet_polys.append((pts, [s.r_sheet, s.r_sheet, 0.0, 0.0], color))

    lines: list[str] = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{s.size}" height="{s.size}" '
        f'viewBox="0 0 {s.size} {s.size}" version="1">',
    ]

    # Outer Papirus drop shadow (#000000 20%, shifted +shadow_dy)
    if s.shadow_dy > 0:
        env_pts: list[Point] = [
            (s.x_left, s.y_top + s.shadow_dy),
            (s.x_tab_r, s.y_top + s.shadow_dy),
            (s.x_tab_shoulder, s.sheets[0].y_top + s.shadow_dy),
        ]
        env_radii: list[float] = [s.r_outer, s.r_outer * 0.9, 0.0]
        for idx, sh in enumerate(s.sheets):
            next_y = s.sheets[idx + 1].y_top if idx + 1 < len(s.sheets) else s.y_front_top
            env_pts.append((sh.x_tr, sh.y_top + s.shadow_dy))
            env_radii.append(s.r_sheet)
            env_pts.append((sh.x_tr, next_y + s.shadow_dy))
            env_radii.append(0.0)
        env_pts.extend(
            [
                (front_tr[0], front_tr[1] + s.shadow_dy),
                (front_br[0], front_br[1] + s.shadow_dy),
                (s.x_bl, s.y_bot + s.shadow_dy),
            ]
        )
        env_radii.extend([s.r_outer, s.r_outer, s.r_spine])
        lines.append(f' <path style="opacity:0.2" d="{_rounded_polygon_path(env_pts, env_radii)}"/>')

    # Layer 1: Back grey folder cover
    lines.append(f' <path style="fill:{BACK_GREY}" d="{_rounded_polygon_path(back_pts, back_radii)}"/>')

    # Layers 2-4: Blue, Green, Yellow sheets with crisp inter-sheet cast shadows
    dx_sh = s.sheet_shadow_dx * 0.85
    for pts, radii, color in sheet_polys:
        sh_tl, sh_bl = pts[0], pts[3]
        cast_pts = [
            (sh_tl[0] - dx_sh, sh_tl[1] + 0.55 * sc),
            (sh_tl[0] + 1.8 * sc, sh_tl[1] + 0.55 * sc),
            (sh_bl[0] + 1.4 * sc, sh_bl[1]),
            (sh_bl[0] - dx_sh * 0.3, sh_bl[1]),
        ]
        lines.append(
            f' <path style="opacity:0.16" d="{_rounded_polygon_path(cast_pts, [s.r_sheet, 0, 0, 0])}"/>'
        )
        lines.append(f' <path style="fill:{color}" d="{_rounded_polygon_path(pts, radii)}"/>')

    # Cast shadow from front cover onto frontmost yellow sheet
    front_sh_pts = [
        (front_tl[0] - dx_sh * 1.05, front_tl[1] + 0.65 * sc),
        (front_tl[0] + 2.0 * sc, front_tl[1] + 0.65 * sc),
        (s.x_bl + 2.4 * sc, s.y_bot - spine_inset_y),
        (s.x_bl + 0.9 * sc, s.y_bot - spine_inset_y),
    ]
    lines.append(
        f' <path style="opacity:0.18" d="{_rounded_polygon_path(front_sh_pts, [s.r_outer, 0, 0, 0])}"/>'
    )

    # Layer 5: Pure flat Soft Pewter front folder cover
    lines.append(f' <path style="fill:{FRONT_GREY}" d="{_rounded_polygon_path(front_pts, front_radii)}"/>')

    # Standard Papirus top-edge highlights (#ffffff)
    if s.hi_thick > 0:
        back_hi = _top_edge_highlight_path(
            back_pts[5],
            back_pts[0],
            back_pts[1],
            back_pts[2],
            back_radii[0],
            back_radii[1],
            s.hi_thick,
        )
        lines.append(f' <path style="opacity:{BACK_HI_OPACITY};fill:#ffffff" d="{back_hi}"/>')

        for pts, radii, _ in sheet_polys:
            sh_hi = _top_edge_highlight_path(
                pts[3],
                pts[0],
                pts[1],
                pts[2],
                radii[0],
                radii[1],
                s.hi_thick,
            )
            lines.append(f' <path style="opacity:{SHEET_HI_OPACITY};fill:#ffffff" d="{sh_hi}"/>')

        front_hi = _top_edge_highlight_path(
            front_bl,
            front_tl,
            front_tr,
            front_br,
            front_radii[0],
            front_radii[1],
            s.hi_thick,
        )
        lines.append(f' <path style="opacity:{FRONT_HI_OPACITY};fill:#ffffff" d="{front_hi}"/>')

    lines.append("</svg>\n")
    return "\n".join(lines)
