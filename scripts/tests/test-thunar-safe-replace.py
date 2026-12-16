#!/usr/bin/env python3
"""End-to-end headless Wayfire test for Thunar & Portal Save As conflict safety.

Verifies:
1. Portal Save As collisions default to and focus "Save as New" with numbered
   iteration ("untitled 2.png", "untitled 3.png", continuing counters, compound
   extensions, 4-digit years, and zero-padded suffixes) so Enter saves safely.
2. Portal Save As "Replace" moves the existing file to Trash before returning.
3. Thunar copy & move collisions default to and focus "Save as New" so Enter
   creates the next numbered file without overwriting.
4. Thunar copy & move "Replace" moves the replaced file to Trash with valid
   .trashinfo instead of permanently deleting it.
5. Thunar folder-onto-folder "Replace" merges without trashing the folder.

Usage: scripts/tests/test-thunar-safe-replace.py [path-to-thunar]
"""

import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import time
from urllib.parse import unquote


ROOT = Path(__file__).resolve().parents[2]
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", "/"))

if __name__ == "__main__":
    if len(sys.argv) > 2:
        raise SystemExit(__doc__)
    if str(RUNTIME) != os.environ.get("KANSO_ISOLATED_SESSION") or not RUNTIME.match("/tmp/kanso-test-*/run"):
        raise SystemExit(subprocess.call([
            ROOT / "scripts/run-isolated-session.py", "--", "env", "LC_ALL=C.UTF-8",
            "timeout", "90", sys.executable, *sys.argv,
        ]))

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

PORTAL = "org.freedesktop.portal.Desktop"
BACKEND = "org.freedesktop.impl.portal.desktop.kanso"
OBJECT = "/org/freedesktop/portal/desktop"
REQUEST = "org.freedesktop.portal.Request"
V = GLib.Variant
children = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]


def wayfire(method, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


def views():
    return {v["title"]: v for v in wayfire("window-rules/list-views") if v["mapped"]}


def launch(*argv, log=None, **env):
    process = subprocess.Popen(argv, env={**os.environ, **env}, cwd=Path.home(), stdout=log, stderr=log)
    children.append(process)
    return process


def wait_for(what, condition, timeout_s=10):
    context = GLib.MainContext.default()
    timeout = time.monotonic() + timeout_s
    while time.monotonic() < timeout:
        for proc in children:
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args[0]} exited with {proc.returncode} during {what}")
        while context.iteration(False):
            pass
        if result := condition():
            return result
        time.sleep(0.03)
    raise RuntimeError(f"Timed out waiting for {what}")


def start_session(thunar):
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4"):
        shutil.copytree(skel / folder, config / folder)
    wayfire_cfg = RUNTIME / "wayfire.ini"
    wayfire_cfg.write_text("""[core]
plugins = autostart ipc ipc-rules stipc
xwayland = false
[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""")
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as log:
        launch("wayfire", "-c", wayfire_cfg, log=log, WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
               WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"))
        wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)
    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()

    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    def has_owner(name):
        wait_for(name, lambda: bus.call_sync(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "NameHasOwner", V("(s)", (name,)), None, Gio.DBusCallFlags.NONE, 1500)[0])

    has_owner("org.a11y.atspi.Registry")
    Atspi.init()
    launch(thunar, "--kanso-portal", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    has_owner(BACKEND)
    shutil.copy(ROOT / "packages/thunar/kanso.portal", RUNTIME)
    shutil.copy(skel / "xdg-desktop-portal/portals.conf", RUNTIME)
    launch("/usr/lib/xdg-desktop-portal", XDG_DESKTOP_PORTAL_DIR=str(RUNTIME))
    has_owner(PORTAL)
    return bus


def find(root, name, role=None):
    if role == Atspi.Role.TEXT and root.get_role() == role:
        if root.get_state_set().contains(Atspi.StateType.SHOWING) and Atspi.Text.get_text(root, 0, -1) == name:
            return root
    elif (role is None or root.get_role() == role) and (name is None or root.get_name() == name):
        return root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child and (match := find(child, name, role)):
            return match
    return None


def find_contains(root, substring, role=None):
    if (role is None or root.get_role() == role) and substring in (root.get_name() or ""):
        return root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child and (match := find_contains(child, substring, role)):
            return match
    return None


def click(root, name, role=Atspi.Role.PUSH_BUTTON):
    item = wait_for(name, lambda: find(root, name, role))
    assert Atspi.Action.do_action(item, 0), name


def press(*keys):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def trashed_entries(original_path):
    trash_dir = Path(os.environ["XDG_DATA_HOME"]) / "Trash"
    info_dir = trash_dir / "info"
    files_dir = trash_dir / "files"
    if not info_dir.is_dir():
        return []
    target = str(original_path)
    out = []
    for info in sorted(info_dir.glob("*.trashinfo")):
        for line in info.read_text(encoding="utf-8").splitlines():
            if line.startswith("Path="):
                if unquote(line.split("=", 1)[1]) == target:
                    data_path = files_dir / info.name[: -len(".trashinfo")]
                    if data_path.exists():
                        out.append((data_path, info))
                break
    return out


def test_portal_save_as_numbering_and_trash(bus, desktop):
    responses = {}

    def receive(_bus, _name, path, _iface, _signal, args):
        responses[path] = args.unpack()

    bus.signal_subscribe(PORTAL, REQUEST, "Response", None, None, Gio.DBusSignalFlags.NONE, receive)

    pics = Path.home() / "Pictures"
    pics.mkdir(parents=True)
    for fname, content in [
        ("untitled.png", "orig-untitled"),
        ("archive.tar.gz", "orig-archive"),
        ("Vacation 2026.jpg", "orig-year"),
        ("photo 02.png", "orig-zero"),
    ]:
        (pics / fname).write_text(content)

    def ask_save(token, suggested):
        opts = {
            "handle_token": V("s", token),
            "current_folder": V("ay", os.fsencode(pics) + b"\0"),
            "current_name": V("s", suggested),
            "accept_label": V("s", "_Save"),
        }
        req, = bus.call_sync(PORTAL, OBJECT, "org.freedesktop.portal.FileChooser", "SaveFile",
                             V("(ssa{sv})", ("", token, opts)), None, Gio.DBusCallFlags.NONE, 3000)
        return req, wait_for(token, lambda: find(desktop, token))

    cases = [
        ("Case1", "untitled.png", "untitled 2.png"),
        ("Case2", "untitled 2.png", "untitled 3.png"),
        ("Case3", "archive.tar.gz", "archive 2.tar.gz"),
        ("Case4", "Vacation 2026.jpg", "Vacation 2026 2.jpg"),
        ("Case5", "photo 02.png", "photo 02 2.png"),
    ]
    for token, existing_name, expected_new in cases:
        if not (pics / existing_name).exists():
            (pics / existing_name).write_text(f"orig-{existing_name}")
        req, win = ask_save(token, existing_name)
        click(win, "Save")
        wait_for(f"conflict prompt {token}", lambda: find_contains(desktop, f"Save as “{expected_new}”"))
        save_new = wait_for("Save as New btn", lambda: find(desktop, "Save as New", Atspi.Role.PUSH_BUTTON))
        wait_for("Save as New focused", lambda: save_new.get_state_set().contains(Atspi.StateType.FOCUSED))
        press("KEY_ENTER")
        code, res = wait_for(f"response {token}", lambda: responses.get(req))
        assert code == 0 and res["uris"] == [(pics / expected_new).as_uri()], (token, code, res)
        assert (pics / existing_name).is_file(), f"{existing_name} must remain untouched"

    # Replace must move existing file to Trash before returning original URI.
    req, win = ask_save("ReplaceUntitled", "untitled.png")
    click(win, "Save")
    wait_for("replace conflict prompt", lambda: find_contains(desktop, "will be moved to the Trash"))
    click(desktop, "Replace")
    code, res = wait_for("replace response", lambda: responses.get(req))
    assert code == 0 and res["uris"] == [(pics / "untitled.png").as_uri()], (code, res)
    assert not (pics / "untitled.png").exists(), "Existing file must have moved to Trash"
    trashed = trashed_entries(pics / "untitled.png")
    assert trashed and trashed[-1][0].read_text() == "orig-untitled", trashed


def test_thunar_copy_move_and_merge(thunar, bus, desktop):
    work = Path.home() / "ThunarWork"
    src1 = work / "Src1"
    src2 = work / "Src2"
    src3 = work / "Src3"
    dst = work / "Dst"
    for d in (src1, src2, src3, dst):
        d.mkdir(parents=True)

    (dst / "untitled.png").write_text("dst-v1")
    (src1 / "untitled.png").write_text("src1-copy")
    (src2 / "untitled.png").write_text("src2-move")
    (src3 / "untitled.png").write_text("src3-move-replace")

    launch(thunar, "--daemon", NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
    wait_for("org.xfce.Thunar", lambda: bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "NameHasOwner", V("(s)", ("org.xfce.Thunar",)), None, Gio.DBusCallFlags.NONE, 1500)[0])

    def call_async(method, uris, target_dir):
        bus.call(
            "org.xfce.Thunar", "/org/xfce/FileManager", "org.xfce.FileManager", method,
            V("(sassss)", (str(work), uris, target_dir.as_uri(), "", "")),
            None, Gio.DBusCallFlags.NONE, 10000, None, None,
        )

    # 1. Thunar CopyInto conflict -> Enter activates Save as New ("untitled 2.png").
    call_async("CopyInto", [(src1 / "untitled.png").as_uri()], dst)
    dlg = wait_for("Thunar copy conflict dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    wait_for("preview untitled 2.png", lambda: find_contains(dlg, "Save as “untitled 2.png”"))
    wait_for("trash hint", lambda: find_contains(dlg, "moved to the Trash"))
    save_new = wait_for("Thunar Save as New", lambda: find(dlg, "Save as New", Atspi.Role.PUSH_BUTTON))
    wait_for("Thunar Save as New focused", lambda: save_new.get_state_set().contains(Atspi.StateType.FOCUSED))
    press("KEY_ENTER")
    wait_for("untitled 2.png created", lambda: (dst / "untitled 2.png").is_file()
             and (dst / "untitled 2.png").read_text() == "src1-copy")
    assert (dst / "untitled.png").read_text() == "dst-v1"
    assert not trashed_entries(dst / "untitled.png")

    # 2. Thunar CopyInto conflict -> Replace moves old dst/untitled.png to Trash.
    call_async("CopyInto", [(src1 / "untitled.png").as_uri()], dst)
    dlg = wait_for("Thunar copy replace dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    wait_for("preview untitled 3.png", lambda: find_contains(dlg, "Save as “untitled 3.png”"))
    click(dlg, "Replace")
    wait_for("dst/untitled.png replaced by copy", lambda: (dst / "untitled.png").read_text() == "src1-copy")
    trashed = trashed_entries(dst / "untitled.png")
    assert len(trashed) == 1 and trashed[0][0].read_text() == "dst-v1", trashed

    # 3. Thunar MoveInto conflict -> Enter activates Save as New ("untitled 3.png").
    call_async("MoveInto", [(src2 / "untitled.png").as_uri()], dst)
    dlg = wait_for("Thunar move conflict dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    save_new = wait_for("Thunar move Save as New", lambda: find(dlg, "Save as New", Atspi.Role.PUSH_BUTTON))
    wait_for("Thunar move Save as New focused", lambda: save_new.get_state_set().contains(Atspi.StateType.FOCUSED))
    press("KEY_ENTER")
    wait_for("untitled 3.png moved", lambda: (dst / "untitled 3.png").is_file()
             and (dst / "untitled 3.png").read_text() == "src2-move"
             and not (src2 / "untitled.png").exists())
    assert (dst / "untitled.png").read_text() == "src1-copy"

    # 4. Thunar MoveInto conflict -> Replace moves previous dst/untitled.png to Trash.
    call_async("MoveInto", [(src3 / "untitled.png").as_uri()], dst)
    dlg = wait_for("Thunar move replace dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    click(dlg, "Replace")
    wait_for("dst/untitled.png replaced by move", lambda: (dst / "untitled.png").read_text() == "src3-move-replace"
             and not (src3 / "untitled.png").exists())
    trashed = trashed_entries(dst / "untitled.png")
    assert len(trashed) == 2 and sorted(p.read_text() for p, _ in trashed) == ["dst-v1", "src1-copy"], trashed

    # 5a. Thunar CopyInto folder-onto-folder merges automatically, preserves
    # existing siblings, and trashes only individually replaced child files.
    (src1 / "Album").mkdir()
    (src1 / "Album/new.txt").write_text("new-photo")
    (src1 / "Album/shared.txt").write_text("shared-new")
    (dst / "Album").mkdir()
    (dst / "Album/existing.txt").write_text("keep-me")
    (dst / "Album/shared.txt").write_text("shared-old")
    call_async("CopyInto", [(src1 / "Album").as_uri()], dst)
    dlg = wait_for("Thunar nested file conflict dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    click(dlg, "Replace")
    wait_for("folder copy merged", lambda: (dst / "Album/new.txt").is_file()
             and (dst / "Album/shared.txt").read_text() == "shared-new")
    assert (dst / "Album/existing.txt").read_text() == "keep-me", "Existing folder contents must be preserved"
    assert not trashed_entries(dst / "Album"), "Directory-onto-directory merge must not trash the folder"
    shared_trashed = trashed_entries(dst / "Album/shared.txt")
    assert shared_trashed and shared_trashed[-1][0].read_text() == "shared-old", shared_trashed

    # 5b. Thunar MoveInto folder-onto-folder prompts "Folder already exists"
    # and merges on Replace without trashing the existing folder.
    (src2 / "AlbumMove").mkdir()
    (src2 / "AlbumMove/moved.txt").write_text("moved-photo")
    (dst / "AlbumMove").mkdir()
    (dst / "AlbumMove/existing.txt").write_text("keep-move-me")
    call_async("MoveInto", [(src2 / "AlbumMove").as_uri()], dst)
    dlg = wait_for("Thunar folder conflict dialog", lambda: find(desktop, "Folder already exists", Atspi.Role.DIALOG))
    wait_for("folder merge wording", lambda: find_contains(dlg, "merge with the existing folder"))
    click(dlg, "Replace")
    wait_for("folder move merged", lambda: (dst / "AlbumMove/moved.txt").is_file()
             and (dst / "AlbumMove/moved.txt").read_text() == "moved-photo"
             and not (src2 / "AlbumMove").exists())
    assert (dst / "AlbumMove/existing.txt").read_text() == "keep-move-me"
    assert not trashed_entries(dst / "AlbumMove"), "Folder move-merge must not trash the existing folder"


def run():
    thunar = Path(sys.argv[1]).absolute() if len(sys.argv) == 2 else "thunar"
    bus = start_session(thunar)
    desktop = Atspi.get_desktop(0)
    test_portal_save_as_numbering_and_trash(bus, desktop)
    test_thunar_copy_move_and_merge(thunar, bus, desktop)
    print("PASS: Portal Save As & Thunar safe Save as New default, numbering edge cases, Trash-on-Replace, and folder merge.")


if __name__ == "__main__":
    try:
        run()
    finally:
        for proc in reversed(children):
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
