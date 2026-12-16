#!/usr/bin/env python3
"""End-to-end headless Wayfire test for Thunar drag-to-search and Name column separator.

Usage: scripts/tests/test-thunar-drag-search-and-name-separator.py [path-to-thunar] [--screenshots DIR]
Requires Kanso's Wayfire, grim, python-gobject, and AT-SPI.
"""

from __future__ import annotations

import argparse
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
            "timeout", "120", sys.executable, *sys.argv,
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


def wait_for(what: str, condition, timeout_s: float = 8.0):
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


def find_location_entry(window):
    for e in find_all(window, Atspi.Role.TEXT):
        if e.get_state_set().contains(Atspi.StateType.SHOWING):
            txt = Atspi.Text.get_text(e, 0, -1)
            if txt is not None:
                return e, txt
    return None


def find_search_toggle_button(window):
    for tb in find_all(window, Atspi.Role.TOGGLE_BUTTON):
        name = (tb.get_name() or "").lower()
        desc = (tb.get_description() or "").lower()
        if "search for files" in name or "search for a specific file" in desc:
            area = bounds(tb)
            if area.width > 0 and area.height > 0:
                return tb
    return None


def find_pathbar_filler_point(window, active_crumb_label: str):
    """Return screen (x, y) inside the empty space (filler button) right of the current folder breadcrumb."""
    crumb = wait_for(f"breadcrumb {active_crumb_label}", lambda: find_breadcrumb_button(window, active_crumb_label))
    search_btn = wait_for("Search toggle button", lambda: find_search_toggle_button(window))
    _, origin = view_origin(window)
    c_area = bounds(crumb)
    s_area = bounds(search_btn)
    gap_left = c_area.x + c_area.width + 24
    gap_right = s_area.x - 48
    assert gap_right > gap_left, (c_area.x, c_area.width, s_area.x)
    return origin["x"] + (gap_left + gap_right) / 2.0, origin["y"] + c_area.y + c_area.height / 2.0


def find_breadcrumb_button(window, label: str):
    toolbars = find_all(window, Atspi.Role.TOOL_BAR)
    assert toolbars, "No toolbar found"
    toolbar = toolbars[0]
    for role in (Atspi.Role.TOGGLE_BUTTON, Atspi.Role.PUSH_BUTTON):
        for b in find_all(toolbar, role):
            if (b.get_name() or "") == label and b.get_state_set().contains(Atspi.StateType.SHOWING):
                return b
    return None


def press(*keys: str):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def drag_and_drop(sx: float, sy: float, dx: float, dy: float):
    wayfire("stipc/move_cursor", x=sx, y=sy)
    time.sleep(0.06)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="press")
    time.sleep(0.06)
    steps = 18
    for step in range(1, steps + 1):
        t = step / steps
        wayfire("stipc/move_cursor", x=sx + (dx - sx) * t, y=sy + (dy - sy) * t)
        time.sleep(0.025)
    time.sleep(0.10)
    wayfire("stipc/feed_button", combo="BTN_LEFT", mode="release")
    time.sleep(0.15)


def pixel_luma(pixbuf: GdkPixbuf.Pixbuf, x: int, y: int) -> float:
    n_ch = pixbuf.get_n_channels()
    rowstride = pixbuf.get_rowstride()
    pixels = pixbuf.get_pixels()
    off = y * rowstride + x * n_ch
    r, g, b = pixels[off], pixels[off + 1], pixels[off + 2]
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def capture_and_check_name_separator(window, mode: str, screenshot_dir: Path | None) -> None:
    tree = wait_for("main details tree table", lambda: find_main_tree_table(window))
    name_header = wait_for("Name column header", lambda: find(tree, "Name", Atspi.Role.TABLE_COLUMN_HEADER))
    _, origin = view_origin(window)
    h_area = bounds(name_header)
    t_area = bounds(tree)
    assert h_area.width > 50, f"Unexpected Name header width: {h_area.width}"

    shot = RUNTIME / f"thunar-details-{mode}.png"
    subprocess.run(["grim", str(shot)], check=True)
    if screenshot_dir is not None:
        screenshot_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(shot, screenshot_dir / f"thunar-details-{mode}.png")

    pb = GdkPixbuf.Pixbuf.new_from_file(str(shot))
    sep_x = int(round(origin["x"] + h_area.x + h_area.width - 1))
    # Sample inside the empty lower half of the Details tree view (below the few test rows)
    sample_y_start = int(round(origin["y"] + t_area.y + t_area.height - 120))
    sample_y_end = int(round(origin["y"] + t_area.y + t_area.height - 20))
    assert 0 <= sep_x < pb.get_width() - 6, (sep_x, pb.get_width())
    assert 0 <= sample_y_start < sample_y_end < pb.get_height(), (sample_y_start, sample_y_end, pb.get_height())

    # Check luminance difference between sep_x and neighbors 4 px away.
    deltas = []
    for y in range(sample_y_start, sample_y_end, 4):
        l_sep = pixel_luma(pb, sep_x, y)
        l_left = pixel_luma(pb, sep_x - 4, y)
        l_right = pixel_luma(pb, sep_x + 4, y)
        baseline = 0.5 * (l_left + l_right)
        deltas.append(abs(l_sep - baseline))

    avg_delta = sum(deltas) / len(deltas)
    assert 1.5 <= avg_delta <= 28.0, (
        f"Expected subtle vertical hairline after Name column in {mode} mode at x={sep_x}, "
        f"got avg luma delta={avg_delta:.2f} (samples={deltas[:6]})"
    )
    print(f"  [ok] {mode} mode Name separator verified at x={sep_x}, avg luma delta={avg_delta:.2f}")


def run_tests(thunar_bin: str, screenshot_dir: Path | None) -> None:
    config, desktop = start_session()
    home = Path.home()
    root_dir = home / "DragSearchRoot"
    sub_dir = root_dir / "Workspace"
    nested_folder = sub_dir / "Audio Stems"
    root_dir.mkdir()
    sub_dir.mkdir()
    nested_folder.mkdir()

    file_a = sub_dir / "Quarterly Report.txt"
    file_b = sub_dir / "Notes 2026.md"
    move_me = sub_dir / "MoveMe.txt"
    file_a.write_text("alpha\n", encoding="utf-8")
    file_b.write_text("beta\n", encoding="utf-8")
    move_me.write_text("move-guard\n", encoding="utf-8")

    # Ensure Details view + breadcrumb location bar.
    subprocess.run(
        ["xfconf-query", "-c", "thunar", "-p", "/default-view", "-n", "-t", "string", "-s", "ThunarDetailsView"],
        check=True,
    )
    subprocess.run(
        ["xfconf-query", "-c", "thunar", "-p", "/last-location-bar", "-n", "-t", "string", "-s", "ThunarLocationButtons"],
        check=True,
    )

    thunar_proc = None
    try:
        thunar_proc = launch(thunar_bin, str(sub_dir), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
        win = wait_for("Thunar window Workspace", lambda: find_thunar_window(desktop, "Workspace"))
        focus_thunar(win)
        time.sleep(0.2)

        # 1. Verify subtle Name column vertical separator in Dark mode.
        capture_and_check_name_separator(win, "dark", screenshot_dir)

        # 2. Drag file with spaces into pathbar EMPTY SPACE (filler_widget) -> opens Search with its name.
        cell_a = wait_for("Quarterly Report.txt cell", lambda: find_row_cell(win, "Quarterly Report.txt"))
        sx, sy = screen_center(win, cell_a)
        fx, fy = find_pathbar_filler_point(win, "Workspace")
        drag_and_drop(sx, sy, fx, fy)

        wait_for(
            "Search opened with Quarterly Report.txt",
            lambda: (res := find_location_entry(win)) is not None and res[1] == "Search: Quarterly Report.txt",
        )
        search_btn = wait_for("Search toggle", lambda: find_search_toggle_button(win))
        assert search_btn.get_state_set().contains(Atspi.StateType.CHECKED), "Search toggle should be active"
        assert file_a.exists(), "Original file must NOT be moved or deleted on drag-to-search"

        # 3. While ALREADY searching, drag another file onto the Search icon -> updates Search query.
        # Cancel first to see all files, or wait for search results? Let's test updating while searching
        # by pressing Escape, dragging folder onto Search icon, then dragging a second item onto Search icon!
        press("KEY_ESC")
        wait_for("Search cancelled", lambda: not search_btn.get_state_set().contains(Atspi.StateType.CHECKED))
        time.sleep(0.12)

        # 4. Drag FOLDER ("Audio Stems") onto Search icon -> opens Search with folder's name.
        cell_folder = wait_for("Audio Stems cell", lambda: find_row_cell(win, "Audio Stems"))
        sx, sy = screen_center(win, cell_folder)
        bx, by = screen_center(win, search_btn)
        drag_and_drop(sx, sy, bx, by)

        wait_for(
            "Search opened with Audio Stems",
            lambda: (res := find_location_entry(win)) is not None and res[1] == "Search: Audio Stems",
        )
        assert search_btn.get_state_set().contains(Atspi.StateType.CHECKED)
        assert nested_folder.is_dir(), "Original folder must NOT be moved or deleted"

        # 5. While ALREADY searching ("Search: Audio Stems"), drag Audio Stems (visible in results)
        #    or clear query to see Notes 2026.md and drag it onto the Search icon to verify live query update.
        press("KEY_LEFTCTRL", "KEY_A")
        press("KEY_BACKSPACE")
        # Re-open search with empty query? Instead let's drag Audio Stems (which matches "Audio Stems")
        # onto the Search entry directly, AND test dragging Notes 2026.md after cancelling? Even better:
        # create a file inside Audio Stems called "Stem Match.wav" so BOTH appear in Search results!
        stem_file = nested_folder / "Stem Match.wav"
        stem_file.write_text("wav\n", encoding="utf-8")
        # Wait for search results to include "Audio Stems" and "Stem Match.wav" (or trigger refresh with Escape + search "e")
        press("KEY_ESC")
        wait_for("Search cancelled before update test", lambda: not search_btn.get_state_set().contains(Atspi.StateType.CHECKED))
        time.sleep(0.12)

        # Start search with "Quarterly Report.txt" via Search icon, then drag "Notes 2026.md" via empty search?
        # Even better: press Ctrl+F, type "2026" (so Notes 2026.md is visible in results), then drag Notes 2026.md onto Search icon!
        press("KEY_LEFTCTRL", "KEY_F")
        wait_for("Search entry open", lambda: (res := find_location_entry(win)) is not None and res[1].startswith("Search:"))
        for ch in ("KEY_2", "KEY_0", "KEY_2", "KEY_6"):
            press(ch)
        wait_for(
            "Notes 2026.md visible in search results",
            lambda: find_row_cell(win, "Notes 2026.md") is not None,
        )
        cell_b = find_row_cell(win, "Notes 2026.md")
        assert cell_b is not None
        sx, sy = screen_center(win, cell_b)
        bx, by = screen_center(win, search_btn)
        drag_and_drop(sx, sy, bx, by)
        wait_for(
            "Search updated to Notes 2026.md while already searching",
            lambda: (res := find_location_entry(win)) is not None and res[1] == "Search: Notes 2026.md",
        )
        assert file_b.exists()

        # 6. Drag onto active Search entry itself while searching -> updates search to dropped item's name.
        press("KEY_ESC")
        wait_for("Search cancelled", lambda: not search_btn.get_state_set().contains(Atspi.StateType.CHECKED))
        time.sleep(0.12)
        press("KEY_LEFTCTRL", "KEY_F")
        wait_for("Search entry open for entry-drop test", lambda: (res := find_location_entry(win)) is not None and res[1].startswith("Search:"))
        for ch in ("KEY_R", "KEY_E", "KEY_P"):
            press(ch)
        cell_a2 = wait_for("Quarterly Report.txt in search results", lambda: find_row_cell(win, "Quarterly Report.txt"))
        entry_widget, _ = find_location_entry(win)
        sx, sy = screen_center(win, cell_a2)
        ex, ey = screen_center(win, entry_widget)
        drag_and_drop(sx, sy, ex, ey)
        wait_for(
            "Search updated via drop onto Search entry",
            lambda: (res := find_location_entry(win)) is not None and res[1] == "Search: Quarterly Report.txt",
        )

        # 7. Regression guard: dragging onto an actual FOLDER breadcrumb button ("DragSearchRoot")
        #    must STILL move the file into that folder and must NOT trigger Search.
        press("KEY_ESC")
        wait_for("Search cancelled before breadcrumb folder drop", lambda: not search_btn.get_state_set().contains(Atspi.StateType.CHECKED))
        time.sleep(0.15)
        cell_move = wait_for("MoveMe.txt cell", lambda: find_row_cell(win, "MoveMe.txt"))
        parent_crumb = wait_for("DragSearchRoot breadcrumb", lambda: find_breadcrumb_button(win, "DragSearchRoot"))
        sx, sy = screen_center(win, cell_move)
        cx, cy = screen_center(win, parent_crumb)
        drag_and_drop(sx, sy, cx, cy)
        wait_for("MoveMe.txt moved into DragSearchRoot", lambda: (root_dir / "MoveMe.txt").exists())
        assert not search_btn.get_state_set().contains(Atspi.StateType.CHECKED), (
            "Dropping on a folder breadcrumb must move/copy into that folder, not open Search"
        )

        # 8. Verify subtle Name column vertical separator in Light mode as well.
        stop_proc(thunar_proc)
        thunar_proc = None
        install_theme_mode(config, "light")
        thunar_proc = launch(thunar_bin, str(sub_dir), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
        light_win = wait_for("Thunar light window", lambda: find_thunar_window(desktop, "Workspace"))
        focus_thunar(light_win)
        time.sleep(0.25)
        capture_and_check_name_separator(light_win, "light", screenshot_dir)
    finally:
        stop_proc(thunar_proc)
        for proc in list(children):
            stop_proc(proc)

    print("PASS: Thunar drag-to-search and Name column separator tests succeeded")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("thunar_bin", nargs="?", default="thunar")
    parser.add_argument("--screenshots", type=Path, default=None)
    args = parser.parse_args()
    run_tests(args.thunar_bin, args.screenshots)
