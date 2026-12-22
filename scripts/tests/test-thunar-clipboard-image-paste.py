#!/usr/bin/env python3
"""End-to-end headless Wayfire test for pasting clipboard images in Thunar.

Usage: scripts/tests/test-thunar-clipboard-image-paste.py [path-to-thunar]
Requires Kanso's Wayfire, wl-clipboard (wl-copy/wl-paste), python-gobject, and AT-SPI.
"""

from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if len(sys.argv) > 2:
        raise SystemExit(__doc__)
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "120", sys.executable, *sys.argv,
        ]))

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

V = GLib.Variant
children: list[subprocess.Popen] = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]

# Valid 1x1 red PNG, minimal synthetic JPEG/WebP/BMP payloads (byte-exact checks).
PNG_BYTES = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"
)
JPEG_BYTES = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9"
WEBP_BYTES = b"RIFF\x14\x00\x00\x00WEBPVP8 \x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"
BMP_BYTES = b"BM\x1e\x00\x00\x00\x00\x00\x00\x00\x1a\x00\x00\x00\x0c\x00\x00\x00\x01\x00\x01\x00\x01\x00\x18\x00\x00\x00\xff\x00"

CLIPBOARD_HELPER_CODE = r"""
import base64
import ctypes
import json
import sys
import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gtk

spec = json.loads(sys.argv[1])
ready_path = sys.argv[2]
items = [(mime.encode("utf-8"), base64.b64decode(b64)) for mime, b64 in spec.items()]

libgtk = ctypes.CDLL("libgtk-3.so.0")
libgdk = ctypes.CDLL("libgdk-3.so.0")

class TargetEntry(ctypes.Structure):
    _fields_ = [("target", ctypes.c_char_p), ("flags", ctypes.c_uint), ("info", ctypes.c_uint)]

GET_CB = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint, ctypes.c_void_p)
CLEAR_CB = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p)

libgdk.gdk_atom_intern.argtypes = [ctypes.c_char_p, ctypes.c_int]
libgdk.gdk_atom_intern.restype = ctypes.c_void_p
libgtk.gtk_clipboard_get.argtypes = [ctypes.c_void_p]
libgtk.gtk_clipboard_get.restype = ctypes.c_void_p
libgtk.gtk_clipboard_set_with_data.argtypes = [
    ctypes.c_void_p, ctypes.POINTER(TargetEntry), ctypes.c_uint, GET_CB, CLEAR_CB, ctypes.c_void_p,
]
libgtk.gtk_clipboard_set_with_data.restype = ctypes.c_int
libgtk.gtk_selection_data_get_target.argtypes = [ctypes.c_void_p]
libgtk.gtk_selection_data_get_target.restype = ctypes.c_void_p
libgtk.gtk_selection_data_set.argtypes = [
    ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
]

@GET_CB
def get_cb(cb, selection_data, info, user_data):
    target = libgtk.gtk_selection_data_get_target(selection_data)
    data = items[info][1]
    libgtk.gtk_selection_data_set(selection_data, target, 8, data, len(data))

@CLEAR_CB
def clear_cb(cb, user_data):
    pass

win = Gtk.Window(title="clipboard-helper")
win.set_default_size(120, 80)

def on_focus_in(widget, event):
    if getattr(win, "_set_done", False):
        return False
    win._set_done = True
    arr = (TargetEntry * len(items))()
    for i, (mime_b, _) in enumerate(items):
        arr[i] = TargetEntry(mime_b, 0, i)
    cb = libgtk.gtk_clipboard_get(libgdk.gdk_atom_intern(b"CLIPBOARD", 0))
    ok = libgtk.gtk_clipboard_set_with_data(cb, arr, len(items), get_cb, clear_cb, None)
    assert ok, "gtk_clipboard_set_with_data failed"
    Gdk.Display.get_default().sync()
    with open(ready_path, "w", encoding="utf-8") as fh:
        fh.write("ready\n")
    return False

win.connect("focus-in-event", on_focus_in)
win.connect("destroy", Gtk.main_quit)
win.show_all()
Gtk.main()
"""


def wayfire(method: str, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


def views():
    return {v["title"]: v for v in wayfire("window-rules/list-views") if v["mapped"]}


def launch(*argv, log=None, stdin_data: bytes | None = None, **env):
    stdin = subprocess.PIPE if stdin_data is not None else subprocess.DEVNULL
    process = subprocess.Popen(
        argv,
        env={**os.environ, **env},
        cwd=Path.home(),
        stdin=stdin,
        stdout=log,
        stderr=log,
    )
    if stdin_data is not None:
        assert process.stdin is not None
        process.stdin.write(stdin_data)
        process.stdin.close()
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


def start_session():
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        dst = config / folder
        if dst.exists():
            shutil.rmtree(dst)
        shutil.copytree(skel / folder, dst)

    # Exercise the staged GTK overlay even before installing the package.
    theme = Path(os.environ["XDG_DATA_HOME"]) / "themes/KansoTest/gtk-3.0"
    theme.mkdir(parents=True, exist_ok=True)
    layers = [Path("/usr/share/themes/adw-gtk3-dark/gtk-3.0/gtk.css")]
    layers.extend(skel / "kanso" / name for name in ("tokens-dark.css", "gtk-3.0.css", "extruded.css", "geometry.css"))
    (theme / "gtk.css").write_text("".join(f'@import url("{path.as_uri()}");\n' for path in layers))
    os.environ["GTK_THEME"] = "KansoTest"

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
    return Atspi.get_desktop(0)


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


def find_thunar_app(desktop):
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and "thunar" in (app.get_name() or "").lower():
            return app
    return None


def find_thunar_window(desktop, title_substr: str):
    app = find_thunar_app(desktop)
    if not app:
        return None
    for j in range(app.get_child_count()):
        win = app.get_child_at_index(j)
        if win and win.get_role() == Atspi.Role.FRAME and title_substr in (win.get_name() or ""):
            return win
    return None


def find_error_dialog(desktop):
    app = find_thunar_app(desktop)
    if not app:
        return None
    for j in range(app.get_child_count()):
        child = app.get_child_at_index(j)
        if not child:
            continue
        if child.get_role() in (Atspi.Role.ALERT, Atspi.Role.DIALOG) and child.get_state_set().contains(Atspi.StateType.SHOWING):
            return child
    return None


def dialog_texts(dialog) -> str:
    labels = [lbl.get_name() or "" for lbl in find_all(dialog, Atspi.Role.LABEL)]
    return " ".join(t for t in labels if t)


def dismiss_dialog(desktop, dialog):
    close_btn = find(dialog, "Close", Atspi.Role.PUSH_BUTTON)
    assert close_btn is not None, f"No Close button in dialog: {dialog_texts(dialog)}"
    assert Atspi.Action.do_action(close_btn, 0)
    wait_for("dialog closed", lambda: find_error_dialog(desktop) is None)


def find_view_widget(window):
    # Main folder view is a TABLE/TREE_TABLE or LAYERED_PANE (icon view) that is not the sidebar.
    sidebar = None
    for tree in find_all(window, Atspi.Role.TREE_TABLE) + find_all(window, Atspi.Role.TABLE):
        for i in range(min(tree.get_child_count(), 12)):
            c = tree.get_child_at_index(i)
            if c and c.get_name() in ("Places", "Devices", "Home", "Computer"):
                sidebar = tree
                break
        if sidebar is not None:
            break
    for role in (Atspi.Role.TREE_TABLE, Atspi.Role.TABLE, Atspi.Role.LAYERED_PANE):
        for w in find_all(window, role):
            if w != sidebar and w.get_state_set().contains(Atspi.StateType.SHOWING):
                area = Atspi.Component.get_extents(w, Atspi.CoordType.WINDOW)
                if area.width > 120 and area.height > 120:
                    return w
    return None


def view_origin(window):
    title = window.get_name()
    v = wait_for(f"mapped view {title}", lambda: views().get(title))
    return v["id"], v["base-geometry"]


def focus_thunar(window):
    vid, _ = view_origin(window)
    wayfire("window-rules/focus-view", id=vid)
    time.sleep(0.12)


def empty_view_point(window):
    _, origin = view_origin(window)
    view = wait_for("main view widget", lambda: find_view_widget(window))
    area = Atspi.Component.get_extents(view, Atspi.CoordType.WINDOW)
    return origin["x"] + area.x + area.width * 0.75, origin["y"] + area.y + area.height * 0.75


def popup(window):
    app = window.get_parent()
    for i in range(app.get_child_count()):
        child = app.get_child_at_index(i)
        if not child or child.get_role() != Atspi.Role.WINDOW:
            continue
        if not child.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        if find(child, None, Atspi.Role.MENU) is not None:
            return child
    return None


def right_click_point(window, x: float, y: float):
    wayfire("stipc/move_cursor", x=x, y=y)
    time.sleep(0.05)
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="full")
    return wait_for("context menu", lambda: popup(window))


def close_popup(window):
    wayfire("stipc/feed_key", key="KEY_ESC", state=True)
    wayfire("stipc/feed_key", key="KEY_ESC", state=False)
    wait_for("context menu closed", lambda: popup(window) is None)


def press(*keys: str):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def set_clipboard_single(mime: str, data: bytes) -> subprocess.Popen:
    proc = launch("wl-copy", "-f", "-t", mime, stdin_data=data)
    wait_for(
        f"clipboard {mime}",
        lambda: mime in subprocess.run(["wl-paste", "--list-types"], capture_output=True, text=True).stdout.splitlines(),
    )
    return proc


def set_clipboard_multi(payloads: dict[str, bytes]) -> subprocess.Popen:
    ready = RUNTIME / f"cb-ready-{time.monotonic_ns()}"
    encoded = {k: base64.b64encode(v).decode("ascii") for k, v in payloads.items()}
    proc = launch(sys.executable, "-c", CLIPBOARD_HELPER_CODE, json.dumps(encoded), str(ready))
    wait_for("clipboard-helper window", lambda: "clipboard-helper" in views())
    helper_id = views()["clipboard-helper"]["id"]
    wayfire("window-rules/focus-view", id=helper_id)
    wait_for("multi-target clipboard ready", lambda: ready.exists())
    expected = set(payloads.keys())
    wait_for(
        f"clipboard targets {sorted(expected)}",
        lambda: expected.issubset(
            set(subprocess.run(["wl-paste", "--list-types"], capture_output=True, text=True).stdout.splitlines())
        ),
    )
    return proc


def launch_thunar(thunar_bin: str, desktop, directory: Path):
    proc = launch(thunar_bin, str(directory), NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    win = wait_for(f"Thunar window {directory.name}", lambda: find_thunar_window(desktop, directory.name))
    focus_thunar(win)
    return proc, win


def selection_menu(win, title):
    cell = wait_for(title, lambda: find(win, title, Atspi.Role.TABLE_CELL) or find(win, title))
    _, origin = view_origin(win)
    area = Atspi.Component.get_extents(cell, Atspi.CoordType.WINDOW)
    if not area.width:
        area = Atspi.Component.get_extents(cell.get_parent(), Atspi.CoordType.WINDOW)
    return right_click_point(win, origin["x"] + area.x + area.width / 2, origin["y"] + area.y + area.height / 2)


def check_quick_bar(menu, paste, enabled):
    items = find_all(menu, Atspi.Role.MENU_ITEM)
    names = ["Cut", "Copy", paste, "Rename...", "Move to Trash"]
    assert [item.get_name() for item in items[:5]] == names
    assert items[2].get_state_set().contains(Atspi.StateType.SENSITIVE) == enabled
    areas = [Atspi.Component.get_extents(item, Atspi.CoordType.WINDOW) for item in items[:6]]
    # GTK reserves space for the popup shadow outside the GtkMenu.
    frame = Atspi.Component.get_extents(items[0].get_parent(), Atspi.CoordType.WINDOW)
    assert areas[0].x - frame.x == 4
    assert all(a.y - frame.y == 4 and a.height == 30 and a.width >= 30 for a in areas[:5])
    assert all(a.x + a.width == b.x for a, b in zip(areas[:4], areas[1:5]))
    assert areas[5].height == 26 and areas[5].y > areas[0].y + areas[0].height
    for name in names:
        assert sum(item.get_name() == name for item in items) == 1, name


def run_tests(thunar_bin: str) -> None:
    desktop = start_session()
    home = Path.home()
    work = home / "ClipboardPasteTest"
    subfolder = work / "SubTarget"
    ro_dir = home / "ReadOnlyPasteTest"
    src_dir = home / "SourceFiles"
    work.mkdir()
    subfolder.mkdir()
    ro_dir.mkdir()
    src_dir.mkdir()
    src_file = src_dir / "original.txt"
    src_file.write_text("file-uri-priority-ok\n", encoding="utf-8")

    thunar_proc, win = launch_thunar(thunar_bin, desktop, work)
    cb_proc = None

    try:
        check_quick_bar(selection_menu(win, "SubTarget"), "Paste Into Folder", False)
        close_popup(win)
        # 1. PNG on clipboard: Paste menu item is sensitive, Ctrl+V saves byte-exact PNG,
        #    clipboard keeps image/png intact, second Ctrl+V avoids overwriting.
        cb_proc = set_clipboard_single("image/png", PNG_BYTES)
        focus_thunar(win)
        time.sleep(0.12)

        ex, ey = empty_view_point(win)
        menu = right_click_point(win, ex, ey)
        assert find(menu, "Cut", Atspi.Role.MENU_ITEM) is None
        paste_item = wait_for("Paste menu item", lambda: find(menu, "Paste", Atspi.Role.MENU_ITEM))
        assert paste_item.get_state_set().contains(Atspi.StateType.SENSITIVE), (
            "Expected Paste menu item to be sensitive for image/png clipboard"
        )
        assert Atspi.Action.do_action(paste_item, 0)
        wait_for("menu closed", lambda: popup(win) is None)

        first_pngs = wait_for(
            "first pasted PNG",
            lambda: sorted(work.glob("clipboard-*.png")),
        )
        assert len(first_pngs) == 1, first_pngs
        assert re.fullmatch(r"clipboard-\d{8}-\d{6}\.png", first_pngs[0].name), first_pngs[0].name
        assert first_pngs[0].read_bytes() == PNG_BYTES

        # Clipboard must still have the PNG (so pasting into Telegram still works).
        still_cb = subprocess.run(["wl-paste", "-t", "image/png"], capture_output=True, check=True).stdout
        assert still_cb == PNG_BYTES

        # Immediate Ctrl+V must create a second distinct PNG without overwriting the first.
        focus_thunar(win)
        press("KEY_LEFTCTRL", "KEY_V")
        two_pngs = wait_for(
            "second pasted PNG",
            lambda: sorted(work.glob("clipboard-*.png")) if len(list(work.glob("clipboard-*.png"))) >= 2 else None,
        )
        assert len(two_pngs) == 2, two_pngs
        assert all(p.read_bytes() == PNG_BYTES for p in two_pngs)

        # 2. Paste Into Folder via subfolder context menu.
        check_quick_bar(selection_menu(win, two_pngs[0].name), "Paste", True)
        close_popup(win)
        sub_menu = selection_menu(win, "SubTarget")
        check_quick_bar(sub_menu, "Paste Into Folder", True)
        pif_item = wait_for("Paste Into Folder item", lambda: find(sub_menu, "Paste Into Folder", Atspi.Role.MENU_ITEM))
        assert pif_item.get_state_set().contains(Atspi.StateType.SENSITIVE), (
            "Expected Paste Into Folder to be sensitive for image/png clipboard"
        )
        assert Atspi.Action.do_action(pif_item, 0)
        wait_for("subfolder menu closed", lambda: popup(win) is None)
        sub_pngs = wait_for("PNG pasted into subfolder", lambda: sorted(subfolder.glob("clipboard-*.png")))
        assert len(sub_pngs) == 1 and sub_pngs[0].read_bytes() == PNG_BYTES
        stop_proc(cb_proc)

        # 3. JPEG and WebP MIME types save with .jpg and .webp extensions and exact bytes.
        cb_proc = set_clipboard_single("image/jpeg", JPEG_BYTES)
        focus_thunar(win)
        time.sleep(0.1)
        press("KEY_LEFTCTRL", "KEY_V")
        jpgs = wait_for("pasted JPEG", lambda: sorted(work.glob("clipboard-*.jpg")))
        assert len(jpgs) == 1 and jpgs[0].read_bytes() == JPEG_BYTES
        stop_proc(cb_proc)

        cb_proc = set_clipboard_single("image/webp", WEBP_BYTES)
        focus_thunar(win)
        time.sleep(0.1)
        press("KEY_LEFTCTRL", "KEY_V")
        webps = wait_for("pasted WebP", lambda: sorted(work.glob("clipboard-*.webp")))
        assert len(webps) == 1 and webps[0].read_bytes() == WEBP_BYTES
        stop_proc(cb_proc)

        # 4. Multi-target clipboard (image/bmp + image/png) prefers image/png.
        before_png_count = len(list(work.glob("clipboard-*.png")))
        cb_proc = set_clipboard_multi({"image/bmp": BMP_BYTES, "image/png": PNG_BYTES})
        focus_thunar(win)
        time.sleep(0.12)
        press("KEY_LEFTCTRL", "KEY_V")
        wait_for(
            "preferred PNG over BMP",
            lambda: len(list(work.glob("clipboard-*.png"))) == before_png_count + 1,
        )
        assert list(work.glob("clipboard-*.bmp")) == [], "Should prefer image/png over image/bmp"
        stop_proc(cb_proc)

        # 5. Fallback to secondary image target when primary image target yields empty bytes.
        before_jpg_count = len(list(work.glob("clipboard-*.jpg")))
        cb_proc = set_clipboard_multi({"image/png": b"", "image/jpeg": JPEG_BYTES})
        focus_thunar(win)
        time.sleep(0.12)
        press("KEY_LEFTCTRL", "KEY_V")
        wait_for(
            "fallback JPEG after empty PNG",
            lambda: len(list(work.glob("clipboard-*.jpg"))) == before_jpg_count + 1,
        )
        assert all(p.read_bytes() == JPEG_BYTES for p in work.glob("clipboard-*.jpg"))
        stop_proc(cb_proc)

        # 5. File URI (x-special/gnome-copied-files) takes strict priority over image/png.
        before_png_count = len(list(work.glob("clipboard-*.png")))
        cb_proc = set_clipboard_multi({
            "x-special/gnome-copied-files": f"copy\n{src_file.as_uri()}".encode("utf-8"),
            "image/png": PNG_BYTES,
        })
        focus_thunar(win)
        time.sleep(0.12)
        press("KEY_LEFTCTRL", "KEY_V")
        pasted_file = work / "original.txt"
        wait_for("copied file takes priority over image", lambda: pasted_file.exists())
        assert pasted_file.read_text(encoding="utf-8") == "file-uri-priority-ok\n"
        assert len(list(work.glob("clipboard-*.png"))) == before_png_count
        stop_proc(cb_proc)

        # 6. Plain text clipboard: Paste is insensitive and Ctrl+V shows original error dialog.
        cb_proc = set_clipboard_single("text/plain", b"just plain text")
        focus_thunar(win)
        time.sleep(0.12)
        menu = right_click_point(win, ex, ey)
        paste_item = wait_for("Paste item for text", lambda: find(menu, "Paste", Atspi.Role.MENU_ITEM))
        assert not paste_item.get_state_set().contains(Atspi.StateType.SENSITIVE), (
            "Expected Paste menu item to stay insensitive for plain text"
        )
        close_popup(win)
        press("KEY_LEFTCTRL", "KEY_V")
        err_dlg = wait_for("empty clipboard error dialog", lambda: find_error_dialog(desktop))
        assert "nothing on the clipboard to paste" in dialog_texts(err_dlg).lower(), dialog_texts(err_dlg)
        dismiss_dialog(desktop, err_dlg)
        stop_proc(cb_proc)

        # 7. Read-only directory: pasting image shows error dialog and creates no partial file.
        stop_proc(thunar_proc)
        os.chmod(ro_dir, 0o555)
        try:
            thunar_proc, ro_win = launch_thunar(thunar_bin, desktop, ro_dir)
            cb_proc = set_clipboard_single("image/png", PNG_BYTES)
            focus_thunar(ro_win)
            time.sleep(0.12)
            press("KEY_LEFTCTRL", "KEY_V")
            err_dlg = wait_for("read-only error dialog", lambda: find_error_dialog(desktop))
            assert "failed to paste image from clipboard" in dialog_texts(err_dlg).lower(), dialog_texts(err_dlg)
            dismiss_dialog(desktop, err_dlg)
            assert list(ro_dir.iterdir()) == [], f"Unexpected files in read-only dir: {list(ro_dir.iterdir())}"
            stop_proc(cb_proc)
            cb_proc = None
        finally:
            os.chmod(ro_dir, 0o755)
    finally:
        stop_proc(cb_proc)
        stop_proc(thunar_proc)
        for proc in list(children):
            stop_proc(proc)

    print("PASS: Thunar clipboard image paste tests succeeded")


if __name__ == "__main__":
    run_tests(sys.argv[1] if len(sys.argv) == 2 else "thunar")
