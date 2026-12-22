#!/usr/bin/env python3
"""End-to-end headless Wayfire test for Thunar's draggable standalone side-preview split.

Usage: scripts/tests/test-thunar-standalone-preview-resizable-split.py [path-to-thunar] [--screenshots DIR]
Requires Kanso's Wayfire, grim, python-gobject, xfconf-query, and AT-SPI.
"""

from __future__ import annotations

import argparse
from itertools import groupby
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "180", sys.executable, *sys.argv,
        ]))

import gi
gi.require_version("Atspi", "2.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Atspi, GdkPixbuf, Gio, GLib

V = GLib.Variant
children: list[subprocess.Popen] = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]


def wayfire(method: str, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


def views():
    return {v["title"]: v for v in wayfire("window-rules/list-views") if v["mapped"]}


def launch(*argv, log=None, **env):
    process = subprocess.Popen(
        argv,
        env={**os.environ, **env},
        cwd=Path.home(),
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=log,
    )
    children.append(process)
    return process


def stop_proc(proc: subprocess.Popen | None):
    if proc is None:
        return
    if proc in children:
        children.remove(proc)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def wait_for(what: str, condition, timeout_s: float = 10.0):
    context = GLib.MainContext.default()
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        for proc in list(children):
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args} exited with {proc.returncode} during {what}")
        while context.iteration(False):
            pass
        result = condition()
        if result:
            return result
        time.sleep(0.03)
    raise RuntimeError(f"Timed out waiting for {what}")


def install_theme_mode(config: Path, mode: str) -> None:
    kanso_src = ROOT / "configs/skel/.config/kanso"
    kanso_dst = config / "kanso"
    if kanso_dst.exists():
        shutil.rmtree(kanso_dst)
    shutil.copytree(kanso_src, kanso_dst)
    tokens_file = "tokens-dark.css" if mode == "dark" else "tokens-light.css"
    (kanso_dst / "tokens.css").write_text(f'@import url("{tokens_file}");\n', encoding="utf-8")

    gtk_dir = config / "gtk-3.0"
    gtk_dir.mkdir(parents=True, exist_ok=True)
    prefer_dark = "1" if mode == "dark" else "0"
    theme_name = "adw-gtk3-dark" if mode == "dark" else "adw-gtk3"
    (gtk_dir / "settings.ini").write_text(
        "[Settings]\n"
        f"gtk-theme-name={theme_name}\n"
        f"gtk-application-prefer-dark-theme={prefer_dark}\n"
        "gtk-icon-theme-name=Kanso-Dark\n"
        "gtk-font-name=Google Sans 10\n",
        encoding="utf-8",
    )
    (gtk_dir / "gtk.css").write_text(
        '@import url("../kanso/tokens.css");\n'
        '@import url("../kanso/gtk-3.0.css");\n',
        encoding="utf-8",
    )


def start_session():
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(skel / folder, dst)
    install_theme_mode(config, "dark")

    home = Path.home()
    (home / "Desktop").mkdir(exist_ok=True)
    (config / "user-dirs.dirs").write_text('XDG_DESKTOP_DIR="$HOME/Desktop"\n', encoding="utf-8")

    wayfire_ini = RUNTIME / "wayfire.ini"
    wayfire_ini.write_text("""[core]
plugins = autostart ipc ipc-rules stipc grid
xwayland = false

[output:HEADLESS-1]
mode = 1600x960

[grid]
type = none

[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""", encoding="utf-8")
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as log:
        launch(
            "wayfire", "-c", str(wayfire_ini), log=log,
            WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
            WLR_RENDERER="gles2",
            WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"),
        )
        wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)
    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()

    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    wait_for("AT-SPI registry", lambda: bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "NameHasOwner", V("(s)", ("org.a11y.atspi.Registry",)), None, Gio.DBusCallFlags.NONE, 1500)[0])
    Atspi.init()
    return config, Atspi.get_desktop(0)


def find(root, name=None, role=None):
    if (role is None or root.get_role() == role) and (name is None or root.get_name() == name):
        return root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child and (match := find(child, name, role)):
            return match
    return None


def find_all(root, role):
    out = []
    if root.get_role() == role:
        out.append(root)
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child:
            out.extend(find_all(child, role))
    return out


def find_thunar_window(desktop, title_substr: str):
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if not app or "thunar" not in (app.get_name() or "").lower():
            continue
        for j in range(app.get_child_count()):
            win = app.get_child_at_index(j)
            if win and win.get_role() == Atspi.Role.FRAME and title_substr in (win.get_name() or ""):
                return win
    return None


def view_origin(window):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    return v["id"], v["base-geometry"]


def focus_thunar(window):
    vid, _ = view_origin(window)
    wayfire("window-rules/focus-view", id=vid)
    time.sleep(0.12)


def bounds(item):
    return Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW)


def screen_center(window, item):
    _, origin = view_origin(window)
    area = bounds(item)
    if not area.width:
        area = bounds(item.get_parent())
    return origin["x"] + area.x + area.width / 2.0, origin["y"] + area.y + area.height / 2.0


def find_main_tree_table(window):
    for tree in find_all(window, Atspi.Role.TREE_TABLE) + find_all(window, Atspi.Role.TABLE):
        headers = find_all(tree, Atspi.Role.TABLE_COLUMN_HEADER)
        if any((h.get_name() or "") == "Name" for h in headers):
            return tree
    return None


def find_row_cell(window, name: str):
    tree = find_main_tree_table(window)
    if tree is None:
        return None
    return find(tree, name, Atspi.Role.TABLE_CELL)


def find_label_containing(window, text_substr: str):
    for lbl in find_all(window, Atspi.Role.LABEL):
        if not lbl.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        name = lbl.get_name() or ""
        if text_substr in name:
            return lbl
    return None


def find_right_preview_split_pane(window):
    """Find the vertical GtkPaned inside the right-hand standalone preview pane."""
    tree = find_main_tree_table(window)
    if tree is None:
        return None
    t_area = bounds(tree)
    candidates = []
    for sp in find_all(window, Atspi.Role.SPLIT_PANE):
        if not sp.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        area = bounds(sp)
        if area.x >= t_area.x + t_area.width - 4 and area.width >= 200 and area.height >= 200:
            candidates.append((area.x, sp))
    if not candidates:
        return None
    candidates.sort(key=lambda item: item[0], reverse=True)
    return candidates[0][1]


def find_preview_details_scroll(preview_paned):
    """Return the bottom child (details ScrollPane) of the vertical preview GtkPaned."""
    p_area = bounds(preview_paned)
    best = None
    for i in range(preview_paned.get_child_count()):
        child = preview_paned.get_child_at_index(i)
        if child is None or not child.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        c_area = bounds(child)
        if c_area.height > 0 and c_area.y > p_area.y + 40:
            if best is None or c_area.y > bounds(best).y:
                best = child
    return best


def click_point(x: float, y: float):
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    time.sleep(0.12)


def double_click_point(x: float, y: float):
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    time.sleep(0.07)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="full")
    time.sleep(0.20)


def drag_pointer(sx: float, sy: float, dx: float, dy: float, steps: int = 20, before_release=None):
    wayfire("stipc/move_cursor", x=sx, y=sy)
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
    time.sleep(0.06)
    for step in range(1, steps + 1):
        t = step / steps
        wayfire("stipc/move_cursor", x=sx + (dx - sx) * t, y=sy + (dy - sy) * t)
        time.sleep(0.02)
    time.sleep(0.08)
    if before_release:
        before_release()
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
    time.sleep(0.20)


def make_solid_png(path: Path, width: int, height: int, rgba_u32: int) -> None:
    pb = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, True, 8, width, height)
    pb.fill(rgba_u32)
    pb.savev(str(path), "png", [], [])


def make_pixel_art(path: Path) -> None:
    # Alternating single-pixel columns expose even slight interpolation.
    magenta, cyan = bytes((220, 40, 210)), bytes((20, 210, 215))
    row = (magenta + cyan) * 36 + magenta
    pb = GdkPixbuf.Pixbuf.new_from_bytes(
        GLib.Bytes.new(row * 72), GdkPixbuf.Colorspace.RGB, False, 8, 73, 72, len(row)
    )
    pb.savev(str(path), "png", [], [])


def capture_shot(name: str, screenshot_dir: Path | None) -> GdkPixbuf.Pixbuf:
    shot = RUNTIME / f"{name}.png"
    subprocess.run(["grim", str(shot)], check=True)
    if screenshot_dir is not None:
        screenshot_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(shot, screenshot_dir / f"{name}.png")
    return GdkPixbuf.Pixbuf.new_from_file(str(shot))


def measure_color_bbox(
    pb: GdkPixbuf.Pixbuf,
    rx0: int,
    ry0: int,
    rx1: int,
    ry1: int,
    predicate,
) -> tuple[int, int, int, int] | None:
    n_ch = pb.get_n_channels()
    rowstride = pb.get_rowstride()
    pixels = pb.get_pixels()
    w = pb.get_width()
    h = pb.get_height()
    x0 = max(0, min(w - 1, rx0))
    x1 = max(0, min(w, rx1))
    y0 = max(0, min(h - 1, ry0))
    y1 = max(0, min(h, ry1))

    min_x = x1
    min_y = y1
    max_x = -1
    max_y = -1
    for y in range(y0, y1):
        row = y * rowstride
        for x in range(x0, x1):
            off = row + x * n_ch
            r, g, b = pixels[off], pixels[off + 1], pixels[off + 2]
            if predicate(r, g, b):
                if x < min_x:
                    min_x = x
                if x > max_x:
                    max_x = x
                if y < min_y:
                    min_y = y
                if y > max_y:
                    max_y = y
    if max_x < min_x or max_y < min_y:
        return None
    return (min_x, min_y, max_x - min_x + 1, max_y - min_y + 1)


def is_cyan(r: int, g: int, b: int) -> bool:
    return g > 150 and b > 150 and r < 80


def is_magenta(r: int, g: int, b: int) -> bool:
    return r > 150 and b > 150 and g < 90


def check_preview_spacing(origin, pane, details, filename, image):
    top = image[1] - origin["y"] - pane.y
    title = find(details, filename, Atspi.Role.LABEL)
    assert title is not None
    gap = origin["y"] + bounds(title).y - (image[1] + image[3])
    assert 10 <= top <= 18, f"{filename}: image starts {top}px below pane top"
    assert 20 <= gap <= 32, f"{filename}: filename starts {gap}px below image"


def image_labels(details, path, dimensions):
    size = GLib.format_size_full(path.stat().st_size, GLib.FormatSizeFlags.IEC_UNITS)
    labels = (
        find(details, "Dimensions", Atspi.Role.LABEL),
        find_label_containing(details, dimensions),
        find(details, "Size", Atspi.Role.LABEL),
        find(details, size, Atspi.Role.LABEL),
    )
    return labels if all(labels) else None


def check_pixel_art(shot, origin, pane, details, expected_width):
    x, y = int(origin["x"] + pane.x), int(origin["y"] + pane.y)
    bbox = measure_color_bbox(shot, x, y, x + pane.width, y + pane.height, is_magenta)
    assert bbox, "Missing pixel art"
    left, top, width, height = bbox
    assert abs(width - expected_width) <= 3, (bbox, expected_width)
    assert abs(height - width * 72 / 73) <= 1, bbox
    check_preview_spacing(origin, pane, details, "pixels.png", bbox)
    assert find_label_containing(details, "73 × 72")

    pixels = shot.get_pixels()
    stride = shot.get_n_channels()
    start = (top + height // 2) * shot.get_rowstride() + left * stride
    row = [pixels[i:i + 3] for i in range(start, start + width * stride, stride)]
    assert len(set(row)) == 2, "Pixel edges were blended"
    runs = [len(list(group)) for _, group in groupby(row)]
    assert len(runs) == 73 and max(runs) - min(runs) <= 1, runs


def get_xfconf_int(prop: str) -> int | None:
    res = subprocess.run(
        ["xfconf-query", "-c", "thunar", "-p", prop],
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        return None
    try:
        return int(res.stdout.strip())
    except ValueError:
        return None


def launch_thunar_maximized(thunar_bin: str, folder: Path, desktop, log_file):
    proc = launch(thunar_bin, str(folder), log=log_file, NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    win = wait_for("Thunar window", lambda: find_thunar_window(desktop, folder.name))
    vid, _ = view_origin(win)
    wayfire("grid/slot_c", id=vid)
    focus_thunar(win)
    wait_for(
        "maximized window geometry",
        lambda: view_origin(win)[1]["width"] >= 1500 and view_origin(win)[1]["height"] >= 900,
    )
    time.sleep(0.25)
    return proc, win


def run_tests(thunar_bin: str, screenshot_dir: Path | None) -> None:
    config, desktop = start_session()
    home = Path.home()
    folder = home / "PreviewSplitTest"
    folder.mkdir()

    # High-res 1200x1200 vivid cyan image (> 1024px to also exercise hi-res decode & >512x320 fill)
    make_solid_png(folder / "hero-wide.png", 1200, 1200, 0x14D2D7FF)
    make_pixel_art(folder / "pixels.png")
    make_solid_png(folder / "tiny-icon.png", 64, 64, 0xDC28D2FF)
    make_solid_png(folder / "landscape-a.png", 1920, 1080, 0x14D2D7FF)
    make_solid_png(folder / "landscape-b.png", 1280, 720, 0xDC28D2FF)
    make_solid_png(folder / "portrait.png", 600, 1200, 0x14D2D7FF)
    # Multi-line text file
    (folder / "notes.txt").write_text(
        "".join(f"Line {i:02d}: Kanso resizable side preview verification text\n" for i in range(1, 81)),
        encoding="utf-8",
    )

    log_path = RUNTIME / "thunar.log"
    with log_path.open("w+") as thunar_log:
        proc, win = launch_thunar_maximized(thunar_bin, folder, desktop, thunar_log)
        try:
            # 1. Select hero-wide.png and verify details appear in right pane
            hero_cell = wait_for("hero-wide.png row", lambda: find_row_cell(win, "hero-wide.png"))
            click_point(*screen_center(win, hero_cell))
            wait_for("1200 × 1200 dimensions", lambda: find_label_containing(win, "1200 × 1200"))

            preview_paned = wait_for("vertical preview GtkPaned", lambda: find_right_preview_split_pane(win))
            details_scroll = wait_for("preview details pane", lambda: find_preview_details_scroll(preview_paned))

            # 2. Widen the right side preview pane horizontally to ~760px (like the user's screenshot!)
            _, origin = view_origin(win)
            p_area = bounds(preview_paned)
            left_sep_x = origin["x"] + p_area.x - 1
            left_sep_y = origin["y"] + p_area.y + p_area.height / 2.0
            drag_pointer(left_sep_x, left_sep_y, origin["x"] + origin["width"] - 760, left_sep_y)

            wait_for(
                "right preview pane widened >= 700px",
                lambda: bounds(preview_paned).width >= 700,
            )
            time.sleep(0.35)

            p_area = bounds(preview_paned)
            d_area0 = bounds(details_scroll)
            shot0 = capture_shot("01-dark-default", screenshot_dir)
            bbox0 = measure_color_bbox(
                shot0,
                int(origin["x"] + p_area.x),
                int(origin["y"] + p_area.y),
                int(origin["x"] + p_area.x + p_area.width),
                int(origin["y"] + p_area.y + p_area.height),
                is_cyan,
            )
            assert bbox0 is not None, "Cyan preview image not visible at default split"
            print(f"  [ok] Default split: pane={p_area.width}x{p_area.height}, details_y={d_area0.y}, image={bbox0[2]}x{bbox0[3]}")

            # 3. Drag the bottom horizontal separator DOWN so the image has much more vertical space!
            sep_x = origin["x"] + p_area.x + p_area.width / 2.0
            sep_y0 = origin["y"] + d_area0.y - 1
            target_sep_y = origin["y"] + p_area.y + p_area.height - 155
            drag_pointer(sep_x, sep_y0, sep_x, target_sep_y)

            wait_for(
                "details pane moved down after drag",
                lambda: bounds(details_scroll).y > d_area0.y + 150,
            )
            time.sleep(0.35)  # allow async 2048px hi-res decode + repaint
            d_area1 = bounds(details_scroll)
            shot1 = capture_shot("02-dark-dragged-down", screenshot_dir)
            bbox1 = measure_color_bbox(
                shot1,
                int(origin["x"] + p_area.x),
                int(origin["y"] + p_area.y),
                int(origin["x"] + p_area.x + p_area.width),
                int(origin["y"] + p_area.y + p_area.height),
                is_cyan,
            )
            assert bbox1 is not None, "Cyan preview image missing after dragging down"
            assert bbox1[3] > bbox0[3] + 150 and bbox1[2] > bbox0[2] + 150, (
                f"Expected image to grow significantly: before={bbox0}, after={bbox1}"
            )
            assert bbox1[2] > 600 and bbox1[3] > 600, (
                f"Expected image to exceed legacy 512x320 cap when dragged larger, got {bbox1[2]}x{bbox1[3]}"
            )
            print(f"  [ok] Dragged DOWN: details_y={d_area1.y}, image={bbox1[2]}x{bbox1[3]} (exceeds 512x320 cap!)")

            # 4. Drag the bottom horizontal separator UP to verify smooth shrinking without lockup
            sep_y1 = origin["y"] + d_area1.y - 1
            up_target_y = origin["y"] + p_area.y + 220
            drag_pointer(sep_x, sep_y1, sep_x, up_target_y)

            wait_for(
                "details pane moved up after upward drag",
                lambda: bounds(details_scroll).y < d_area0.y - 120,
            )
            time.sleep(0.25)
            d_area2 = bounds(details_scroll)
            shot2 = capture_shot("03-dark-dragged-up", screenshot_dir)
            bbox2 = measure_color_bbox(
                shot2,
                int(origin["x"] + p_area.x),
                int(origin["y"] + p_area.y),
                int(origin["x"] + p_area.x + p_area.width),
                int(origin["y"] + p_area.y + p_area.height),
                is_cyan,
            )
            assert bbox2 is not None, "Cyan preview image missing after dragging up"
            assert bbox2[3] < bbox0[3] - 80, f"Expected image to shrink when dragged up: default={bbox0}, up={bbox2}"
            print(f"  [ok] Dragged UP: details_y={d_area2.y}, image={bbox2[2]}x{bbox2[3]}")

            # 5. Verify horizontal paned_right can shrink back narrower even after showing a huge image
            cur_p = bounds(preview_paned)
            drag_pointer(
                origin["x"] + cur_p.x - 1,
                left_sep_y,
                origin["x"] + origin["width"] - 340,
                left_sep_y,
            )
            wait_for(
                "right pane narrowed back <= 400px",
                lambda: bounds(preview_paned).width <= 400,
            )
            # Widen back to ~720px for remaining checks
            cur_p = bounds(preview_paned)
            drag_pointer(
                origin["x"] + cur_p.x - 1,
                left_sep_y,
                origin["x"] + origin["width"] - 720,
                left_sep_y,
            )
            wait_for("right pane widened back >= 660px", lambda: bounds(preview_paned).width >= 660)
            print("  [ok] Horizontal pane shrink & re-widen verified")

            # 6. Drag bottom separator down to a custom height and verify text preview follows it
            p_area = bounds(preview_paned)
            d_now = bounds(details_scroll)
            sep_x = origin["x"] + p_area.x + p_area.width / 2.0
            custom_sep_y = origin["y"] + p_area.y + p_area.height - 170
            drag_pointer(sep_x, origin["y"] + d_now.y - 1, sep_x, custom_sep_y)
            wait_for("custom split position applied", lambda: bounds(details_scroll).y > d_area0.y + 130)
            custom_details_y = bounds(details_scroll).y

            notes_cell = wait_for("notes.txt row", lambda: find_row_cell(win, "notes.txt"))
            click_point(*screen_center(win, notes_cell))
            text_widget = wait_for(
                "text preview widget",
                lambda: find(preview_paned, None, Atspi.Role.TEXT),
            )
            time.sleep(0.25)
            text_h_tall = bounds(text_widget).height
            capture_shot("04-dark-text-tall", screenshot_dir)
            assert text_h_tall > 550, f"Expected tall text preview card > 550px, got {text_h_tall}"

            # Drag separator up on text preview and verify text card shrinks cleanly
            d_text = bounds(details_scroll)
            drag_pointer(sep_x, origin["y"] + d_text.y - 1, sep_x, origin["y"] + p_area.y + 280)
            wait_for("text preview shrunk", lambda: bounds(text_widget).height < text_h_tall - 150)
            text_h_short = bounds(text_widget).height
            print(f"  [ok] Text preview card resizes with separator: tall={text_h_tall}px -> short={text_h_short}px")

            # Drag back down to custom_sep_y for persistence + tiny image + empty-state checks
            d_text = bounds(details_scroll)
            drag_pointer(sep_x, origin["y"] + d_text.y - 1, sep_x, custom_sep_y)
            wait_for("custom split restored", lambda: abs(bounds(details_scroll).y - custom_details_y) <= 16)
            custom_details_y = bounds(details_scroll).y

            # 7. A tiny image honors the saved height, bounded by available width.
            tiny_cell = wait_for("tiny-icon.png row", lambda: find_row_cell(win, "tiny-icon.png"))
            click_point(*screen_center(win, tiny_cell))
            wait_for("64 × 64 dimensions", lambda: find_label_containing(win, "64 × 64"))
            time.sleep(0.25)
            shot_tiny = capture_shot("05-dark-tiny-zoom", screenshot_dir)
            tiny_bbox = measure_color_bbox(
                shot_tiny,
                int(origin["x"] + p_area.x),
                int(origin["y"] + p_area.y),
                int(origin["x"] + p_area.x + p_area.width),
                int(origin["y"] + p_area.y + p_area.height),
                is_magenta,
            )
            assert tiny_bbox is not None, "Tiny magenta image not visible"
            edge = min(p_area.width, custom_details_y - p_area.y - 1) - 28
            assert edge > 600 and tiny_bbox[2:] == (edge, edge), (tiny_bbox, edge)
            check_preview_spacing(origin, p_area, details_scroll, tiny_cell.get_name(), tiny_bbox)
            print(f"  [ok] Saved divider enlarges 64×64 to {edge}×{edge}")

            # Switch between screenshots under a tall saved split. Both values
            # update in place without displacing Size or rebuilding the labels.
            labels = image_labels(details_scroll, folder / "tiny-icon.png", "64 × 64")
            assert labels
            landscape = find_row_cell(win, "landscape-a.png")
            click_point(*screen_center(win, landscape))
            wide = wait_for("landscape details", lambda: image_labels(
                details_scroll, folder / "landscape-a.png", "1920 × 1080"))
            assert labels == wide, "Image metadata widgets were replaced"
            wide_y = [bounds(label).y for label in wide]
            shot = capture_shot("05-dark-landscape", screenshot_dir)
            x, y = int(origin["x"] + p_area.x), int(origin["y"] + p_area.y)
            bbox = measure_color_bbox(shot, x, y, x + p_area.width, y + p_area.height, is_cyan)
            assert bbox and abs(bbox[2] - (p_area.width - 28)) <= 2
            assert abs(bbox[3] - bbox[2] * 9 / 16) <= 1
            check_preview_spacing(origin, p_area, details_scroll, landscape.get_name(), bbox)
            for key in ["KEY_DOWN", "KEY_UP"] * 4 + ["KEY_DOWN"]:
                wayfire("stipc/feed_key", key=key, state=True)
                wayfire("stipc/feed_key", key=key, state=False)
            final = wait_for("latest image details", lambda: image_labels(
                details_scroll, folder / "landscape-b.png", "1280 × 720"))
            assert final == wide and [bounds(label).y for label in final] == wide_y
            shot = capture_shot("05-dark-switched", screenshot_dir)
            switched = measure_color_bbox(shot, x, y, x + p_area.width, y + p_area.height, is_magenta)
            assert switched == bbox, (switched, bbox)
            check_preview_spacing(origin, p_area, details_scroll, "landscape-b.png", switched)
            assert image_labels(details_scroll, folder / "landscape-b.png", "1280 × 720") == wide
            assert get_xfconf_int("/last-preview-separator-position") == custom_details_y - p_area.y - 1
            print("  [ok] Top-aligned images, stable metadata and latest selection after rapid switching")

            # 8. Deselect -> empty state hides details, reselect -> preserves dragged split position
            tree = find_main_tree_table(win)
            t_area = bounds(tree)
            click_point(origin["x"] + t_area.x + t_area.width / 2.0, origin["y"] + t_area.y + t_area.height - 40)
            wait_for("empty preview label", lambda: find_label_containing(win, "Select a file to preview"))
            click_point(*screen_center(win, hero_cell))
            wait_for("1200 × 1200 restored", lambda: find_label_containing(win, "1200 × 1200"))
            time.sleep(0.2)
            reselected_details_y = bounds(details_scroll).y
            assert abs(reselected_details_y - custom_details_y) <= 12, (
                f"Split position drifted across empty state: before={custom_details_y}, after={reselected_details_y}"
            )
            print(f"  [ok] Split position preserved across empty-selection toggle ({reselected_details_y})")

            # 9. Check xfconf persistence value saved by drag
            saved_pos = wait_for(
                "xfconf last-preview-separator-position saved",
                lambda: (val := get_xfconf_int("/last-preview-separator-position")) is not None and val > 500 and val,
            )
            print(f"  [ok] Persisted /last-preview-separator-position = {saved_pos}")
        finally:
            stop_proc(proc)
            time.sleep(0.25)

        # 10. Relaunch in Light mode and verify persisted split position restores + double-click reset works!
        install_theme_mode(config, "light")
        proc2, win2 = launch_thunar_maximized(thunar_bin, folder, desktop, thunar_log)
        try:
            # A portrait can use the full saved height even at the initial narrow width.
            portrait = wait_for("portrait row (relaunch)", lambda: find_row_cell(win2, "portrait.png"))
            click_point(*screen_center(win2, portrait))
            wait_for("600 × 1200 (relaunch)", lambda: find_label_containing(win2, "600 × 1200"))

            preview_paned2 = wait_for("preview paned (relaunch)", lambda: find_right_preview_split_pane(win2))
            details_scroll2 = wait_for("details pane (relaunch)", lambda: find_preview_details_scroll(preview_paned2))
            time.sleep(0.3)

            _, origin2 = view_origin(win2)
            p_area2 = bounds(preview_paned2)
            d_restored = bounds(details_scroll2)
            assert abs(d_restored.y - custom_details_y) <= 16, (
                f"Expected persisted split y≈{custom_details_y} after relaunch, got {d_restored.y}"
            )
            hero_cell2 = wait_for("hero-wide.png row (relaunch)", lambda: find_row_cell(win2, "hero-wide.png"))
            click_point(*screen_center(win2, hero_cell2))
            wait_for("1200 × 1200 (relaunch)", lambda: find_label_containing(win2, "1200 × 1200"))
            wait_for("square fits narrow pane", lambda:
                     abs(bounds(details_scroll2).y - p_area2.y - p_area2.width - 1) <= 2)
            # The full saved height returns once the square fits again.
            drag_pointer(
                origin2["x"] + p_area2.x - 1,
                origin2["y"] + p_area2.y + p_area2.height / 2.0,
                origin2["x"] + origin2["width"] - 760,
                origin2["y"] + p_area2.y + p_area2.height / 2.0,
            )
            wait_for("light mode pane widened", lambda: bounds(preview_paned2).width >= saved_pos)
            time.sleep(0.3)
            assert abs(bounds(details_scroll2).y - custom_details_y) <= 16
            capture_shot("06-light-persisted", screenshot_dir)
            print(f"  [ok] Persisted split restored on relaunch (details_y={d_restored.y})")

            # 11. Double-click the horizontal separator to reset to auto default (-1)
            p_area2 = bounds(preview_paned2)
            d_before_reset = bounds(details_scroll2)
            double_click_point(
                origin2["x"] + p_area2.x + p_area2.width / 2.0,
                origin2["y"] + d_before_reset.y - 1,
            )
            wait_for(
                "double-click reset moved separator back to default",
                lambda: bounds(details_scroll2).y < d_before_reset.y - 120,
            )
            reset_val = wait_for(
                "xfconf reset to -1",
                lambda: get_xfconf_int("/last-preview-separator-position") == -1,
            )
            assert reset_val is True
            d_after_reset = bounds(details_scroll2)
            print(f"  [ok] Double-click reset separator: {d_before_reset.y} -> {d_after_reset.y} (xfconf=-1)")

            # 12. Check the image while dragging and after releasing the divider.
            click_point(*screen_center(win2, find_row_cell(win2, "pixels.png")))
            wait_for("pixel art", lambda: image_labels(details_scroll2, folder / "pixels.png", "73 × 72"))
            check_pixel_art(capture_shot("07-auto", screenshot_dir), origin2, p_area2, details_scroll2, 256)
            sx = origin2["x"] + p_area2.x + p_area2.width / 2
            def check_zoom(name, width):
                check_pixel_art(capture_shot(name, screenshot_dir), origin2, p_area2, details_scroll2, width)

            for height in (504, 144, 772):
                target = origin2["y"] + p_area2.y + height + 28
                width = min(height * 73 / 72, p_area2.width - 28)
                drag_pointer(
                    sx, origin2["y"] + bounds(details_scroll2).y - 1, sx, target,
                    before_release=lambda: check_zoom(f"08-drag-{height}", width),
                )
                check_zoom(f"08-zoom-{height}", width)
            double_click_point(sx, origin2["y"] + bounds(details_scroll2).y - 1)
            check_zoom("09-reset", 256)
            print("  [ok] Pixel art stays sharp at automatic, enlarged, reduced and reset sizes")
        finally:
            stop_proc(proc2)

    # 13. Verify zero GTK warnings/criticals on stderr
    log_text = log_path.read_text(encoding="utf-8", errors="replace")
    bad_lines = [
        line for line in log_text.splitlines()
        if any(tok in line for tok in ("Gtk-WARNING", "Gtk-CRITICAL", "GLib-GObject-CRITICAL", "GLib-CRITICAL"))
    ]
    assert not bad_lines, "Unexpected GTK/GLib warnings in Thunar log:\n" + "\n".join(bad_lines)
    print("  [ok] Zero GTK/GLib warnings or criticals")
    print("PASS: Thunar standalone side-preview draggable bottom separator verified end-to-end.")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("thunar_bin", nargs="?", default="/usr/bin/thunar")
    parser.add_argument("--screenshots", type=Path, default=None)
    args = parser.parse_args()
    try:
        run_tests(args.thunar_bin, args.screenshots)
    finally:
        for proc in list(children):
            stop_proc(proc)


if __name__ == "__main__":
    main()
