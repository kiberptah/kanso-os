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
6. Stale confirmations and unavailable Trash never authorize overwrites.
7. Temporary copies leave unrelated .partial~ files alone.
8. Creation, deletion, Undo and Redo use the same recovery policy.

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


def has_contents(path, expected):
    # An approved Replace moves the original before publishing the new file.
    try:
        return path.read_text() == expected
    except FileNotFoundError:
        return False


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

    # Another program can replace a file while the confirmation is open.
    changed = pics / "changed.txt"
    changed.write_text("before")
    req, win = ask_save("Changed", changed.name)
    click(win, "Save")
    wait_for("replace before external change", lambda: find_contains(desktop, "will be moved to the Trash"))
    changed.rename(pics / "earlier.txt")
    changed.write_text("different file")
    click(desktop, "Replace")
    wait_for("stale confirmation refused", lambda: find_contains(win, "The file changed."))
    assert req not in responses and changed.read_text() == "different file"
    click(win, "Cancel")
    assert wait_for("changed request cancelled", lambda: responses.get(req))[0] == 1

    # Force the real Trash operation to fail *after* the capability check.
    req, win = ask_save("FailedTrash", changed.name)
    click(win, "Save")
    wait_for("replace before Trash failure", lambda: find_contains(desktop, "will be moved to the Trash"))
    trash_info = Path(os.environ["XDG_DATA_HOME"]) / "Trash/info"
    trash_info.chmod(0o500)
    try:
        click(desktop, "Replace")
        wait_for("Trash failure shown", lambda: find_contains(win, "Could not move the existing file"))
        assert req not in responses and changed.read_text() == "different file"
    finally:
        trash_info.chmod(0o700)
    click(win, "Cancel")
    assert wait_for("failed request cancelled", lambda: responses.get(req))[0] == 1
    assert not trashed_entries(changed)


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
    wait_for("dst/untitled.png replaced by copy", lambda: has_contents(dst / "untitled.png", "src1-copy"))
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
    assert has_contents(dst / "untitled.png", "src1-copy")

    # 4. Thunar MoveInto conflict -> Replace moves previous dst/untitled.png to Trash.
    call_async("MoveInto", [(src3 / "untitled.png").as_uri()], dst)
    dlg = wait_for("Thunar move replace dialog", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    click(dlg, "Replace")
    wait_for("dst/untitled.png replaced by move", lambda: has_contents(dst / "untitled.png", "src3-move-replace")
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
             and has_contents(dst / "Album/shared.txt", "shared-new"))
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

    # Exercise partial transfers with a colliding user file. Even an explicit
    # Replace only authorizes trashing the named destination.
    subprocess.run(["xfconf-query", "-c", "thunar", "-p", "/misc-transfer-use-partial",
                    "-n", "-t", "string", "-s", "THUNAR_USE_PARTIAL_MODE_ALWAYS"], check=True)
    (dst / "draft.txt.partial~").write_text("previous transfer")
    (dst / "draft.txt").write_text("previous draft")
    (src1 / "draft.txt").write_text("latest")
    call_async("CopyInto", [(src1 / "draft.txt").as_uri()], dst)
    dlg = wait_for("partial copy conflict", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    click(dlg, "Replace")
    wait_for("partial copy complete", lambda: (dst / "draft.txt").exists()
             and has_contents(dst / "draft.txt", "latest"))
    assert (dst / "draft.txt.partial~").read_text() == "previous transfer"
    assert trashed_entries(dst / "draft.txt")[0][0].read_text() == "previous draft"

    # A merge is not consent to replace children of the same name.
    for folder in (src2, dst):
        (folder / "Nested").mkdir()
        (folder / "Nested/item").write_text(folder.name)
    call_async("MoveInto", [(src2 / "Nested").as_uri()], dst)
    dlg = wait_for("nested merge", lambda: find(desktop, "Folder already exists", Atspi.Role.DIALOG))
    click(dlg, "Replace")
    dlg = wait_for("separate child conflict", lambda: find(desktop, "File already exists", Atspi.Role.DIALOG))
    wait_for("child save as new", lambda: find_contains(dlg, "Save as “item 2”"))
    press("KEY_ENTER")
    wait_for("nested child moved", lambda: (dst / "Nested/item 2").is_file()
             and not (src2 / "Nested").exists())
    assert (dst / "Nested/item").read_text() == dst.name
    assert (dst / "Nested/item 2").read_text() == src2.name
    assert not trashed_entries(dst / "Nested/item")


def manager_call(bus, method, signature, *args, interface="org.xfce.FileManager"):
    bus.call("org.xfce.Thunar", "/org/xfce/FileManager", interface, method,
             V(signature, args), None, Gio.DBusCallFlags.NONE, 10000, None, None)


def expect_focus(root, label):
    button = wait_for(label, lambda: find(root, label, Atspi.Role.PUSH_BUTTON))
    wait_for(f"{label} focus", lambda: button.get_state_set().contains(Atspi.StateType.FOCUSED))


def test_create_conflicts(bus, desktop):
    work = Path.home() / "Create"
    work.mkdir()
    original = work / "New File"
    original.write_text("original")

    def create(kind, name):
        manager_call(bus, "CreateFile", "(ssss)", work.as_uri(), kind, "", "")
        dialog = wait_for(name, lambda: find(desktop, "Create " + name, Atspi.Role.DIALOG))
        click(dialog, "Create")
        wait_for("numbered preview", lambda: find_contains(desktop, f"Save as “{name} 2”"))
        expect_focus(desktop, "Save as New")

    create("text/plain", "New File")
    (work / "New File 2").write_text("other writer")
    press("KEY_ENTER")
    wait_for("exclusive numbered file", lambda: (work / "New File 3").is_file())
    assert original.read_text() == "original"
    assert (work / "New File 2").read_text() == "other writer"
    assert not trashed_entries(original)

    template = Path.home() / "letter.txt"
    template.write_text("template contents")
    (work / template.name).write_text("old letter")
    manager_call(bus, "CreateFileFromTemplate", "(ssss)", work.as_uri(), template.as_uri(), "", "")
    dialog = wait_for("template", lambda: find_contains(desktop, "Create Document from template"))
    click(dialog, "Create")
    wait_for("template preview", lambda: find_contains(desktop, "Save as “letter 2.txt”"))
    expect_focus(desktop, "Save as New")
    (work / "letter 2.txt").symlink_to("missing")
    press("KEY_ENTER")
    wait_for("template contents", lambda: has_contents(work / "letter 3.txt", "template contents"))
    assert (work / template.name).read_text() == "old letter"
    assert (work / "letter 2.txt").is_symlink() and not (work / "missing").exists()

    folder = work / "New Folder"
    folder.mkdir()
    (folder / "keep").write_text("important")
    create("inode/directory", "New Folder")
    assert not find(desktop, "Replace", Atspi.Role.PUSH_BUTTON)
    press("KEY_ENTER")
    wait_for("numbered directory", lambda: (work / "New Folder 2").is_dir())
    assert (folder / "keep").read_text() == "important"
    assert not trashed_entries(folder)

    source = Path.home() / "link.txt"
    source.write_text("source")
    destination = work / source.name
    destination.write_text("original")
    for number in (2, 3):
        manager_call(bus, "LinkInto", "(sassss)", str(work), [source.as_uri()], work.as_uri(), "", "")
        wait_for("link preview", lambda: find_contains(desktop, f"Save as “link {number}.txt”"))
        expect_focus(desktop, "Save as New")
        if number == 2:
            press("KEY_ENTER")
            link = work / "link 2.txt"
            wait_for("numbered link", link.is_symlink)
            assert link.resolve() == source and destination.read_text() == "original"
        else:
            click(desktop, "Replace")
            wait_for("replaced link", destination.is_symlink)
            assert destination.resolve() == source
            assert trashed_entries(destination)[0][0].read_text() == "original"


def test_delete_and_undo(bus, desktop):
    work = Path.home() / "DeleteTests"
    work.mkdir()
    keep = work / "keep.txt"
    keep.write_text("keep")
    manager_call(bus, "DisplayFolder", "(sss)", work.as_uri(), "", "")
    wait_for("file manager", lambda: find(desktop, keep.name, Atspi.Role.TABLE_CELL))

    def cancel_with_enter(text):
        wait_for(text, lambda: find_contains(desktop, text))
        expect_focus(desktop, "Cancel")
        press("KEY_ENTER")
        wait_for("cancelled dialog", lambda: not find_contains(desktop, text))

    press("KEY_LEFTCTRL", "KEY_A")
    press("KEY_LEFTSHIFT", "KEY_DELETE")
    cancel_with_enter("permanently delete")
    assert keep.read_text() == "keep" and not trashed_entries(keep)
    press("KEY_DELETE")
    removed = wait_for("plain Delete", lambda: trashed_entries(keep))
    assert not keep.exists() and removed[0][0].read_text() == "keep"
    subprocess.run(["gio", "trash", "--restore", "trash:///keep.txt"], check=True)
    wait_for("restored file", lambda: find(desktop, keep.name, Atspi.Role.TABLE_CELL))
    assert keep.read_text() == "keep" and not trashed_entries(keep)
    trash = "org.xfce.Trash"
    marker = Path(os.environ["XDG_DATA_HOME"]) / "Trash/files"
    entries = set(marker.iterdir())
    assert entries
    manager_call(bus, "EmptyTrash", "(ss)", "", "", interface=trash)
    cancel_with_enter("Remove all files and folders from the Trash?")
    assert set(marker.iterdir()) == entries

    # One unwritable parent must not upgrade an ordinary Delete to a
    # permanent one. Cancel the entire batch before accepting the safe subset.
    locked = Path.home() / "Locked"
    locked.mkdir()
    restricted = locked / "protected.txt"
    restricted.write_text("protected")
    movable = Path.home() / "movable.txt"
    movable.write_text("movable")
    locked.chmod(0o555)
    try:
        def mixed():
            manager_call(bus, "MoveToTrash", "(asss)", [movable.as_uri(), restricted.as_uri()],
                         "", "", interface=trash)

        mixed()
        cancel_with_enter("Trash is unavailable")
        assert movable.read_text() == "movable" and restricted.read_text() == "protected"
        mixed()
        wait_for("mixed selection", lambda: find_contains(desktop, "Trash is unavailable"))
        click(desktop, "Move to Trash")
        wait_for("only supported item trashed", lambda: trashed_entries(movable))
        assert not movable.exists() and restricted.read_text() == "protected"
        assert trashed_entries(movable)[0][0].read_text() == "movable"
    finally:
        locked.chmod(0o755)

    # A copy edited since it was made must remain recoverable after Undo.
    press("KEY_LEFTCTRL", "KEY_A")
    press("KEY_LEFTCTRL", "KEY_C")
    press("KEY_LEFTCTRL", "KEY_V")
    copy = wait_for("copy", lambda: next((p for p in work.iterdir() if p != keep
                                         and has_contents(p, "keep")), None))
    wait_for("copied row", lambda: find(desktop, copy.name, Atspi.Role.TABLE_CELL))
    copy.write_text("edited copy")
    press("KEY_LEFTCTRL", "KEY_Z")
    click(desktop, "Move to Trash")
    moved = wait_for("Undo trashes edited copy", lambda: trashed_entries(copy))
    assert not copy.exists() and moved[0][0].read_text() == "edited copy"
    assert keep.read_text() == "keep"
    wait_for("copy removed", lambda: not find(desktop, copy.name, Atspi.Role.TABLE_CELL))

    # The native create command records history. Cancel Undo once, then
    # retry it after adding content and verify Ctrl+Shift+Z still works.
    press("KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_N")
    dialog = wait_for("create folder", lambda: find(desktop, "Create New Folder", Atspi.Role.DIALOG))
    click(dialog, "Create")
    created = work / "New Folder"
    wait_for("created folder", lambda: find(desktop, created.name, Atspi.Role.TABLE_CELL))
    (created / "edits.txt").write_text("new work")
    press("KEY_LEFTCTRL", "KEY_Z")
    wait_for("Undo offers Trash", lambda: find(desktop, "Move to Trash", Atspi.Role.PUSH_BUTTON))
    click(desktop, "Cancel")
    wait_for("Undo cancelled", lambda: not find(desktop, "Move to Trash", Atspi.Role.PUSH_BUTTON))
    assert (created / "edits.txt").read_text() == "new work"
    trash_info = marker.parent / "info"
    trash_info.chmod(0o500)
    try:
        press("KEY_LEFTCTRL", "KEY_Z")
        click(desktop, "Move to Trash")
        wait_for("failed Undo", lambda: find_contains(desktop, "Could not move"))
        assert (created / "edits.txt").read_text() == "new work"
        press("KEY_ENTER")
        wait_for("error closed", lambda: not find_contains(desktop, "Could not move"))
    finally:
        trash_info.chmod(0o700)

    press("KEY_LEFTCTRL", "KEY_Z")
    click(desktop, "Move to Trash")
    moved = wait_for("Undo trashes edits", lambda: trashed_entries(created))
    assert not created.exists() and (moved[0][0] / "edits.txt").read_text() == "new work"
    wait_for("folder removed", lambda: not find(desktop, created.name, Atspi.Role.TABLE_CELL))
    press("KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_Z")
    wait_for("Redo of folder creation", created.is_dir)
    assert (moved[0][0] / "edits.txt").read_text() == "new work"
    assert keep.read_text() == "keep"

    # A new occupant must not become the target of the next Undo. A
    # cancelled Redo can be retried with the safe numbered alternative.
    wait_for("redone folder row", lambda: find(desktop, created.name, Atspi.Role.TABLE_CELL))
    press("KEY_LEFTCTRL", "KEY_Z")
    click(desktop, "Move to Trash")
    wait_for("Undo after Redo", lambda: not created.exists()
             and not find(desktop, created.name, Atspi.Role.TABLE_CELL))
    created.mkdir()
    (created / "other.txt").write_text("unrelated")
    press("KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_Z")
    expect_focus(desktop, "Save as New")
    click(desktop, "Cancel")
    wait_for("cancelled Redo", lambda: not find(desktop, "Save as New", Atspi.Role.PUSH_BUTTON))
    press("KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_Z")
    expect_focus(desktop, "Save as New")
    press("KEY_ENTER")
    alternate = work / "New Folder 2"
    wait_for("numbered Redo", lambda: find(desktop, alternate.name, Atspi.Role.TABLE_CELL))
    (alternate / "latest.txt").write_text("mine")
    press("KEY_LEFTCTRL", "KEY_Z")
    click(desktop, "Move to Trash")
    saved = wait_for("Undo of numbered Redo", lambda: trashed_entries(alternate))
    assert (saved[0][0] / "latest.txt").read_text() == "mine"
    assert (created / "other.txt").read_text() == "unrelated"


def run():
    thunar = Path(sys.argv[1]).absolute() if len(sys.argv) == 2 else "thunar"
    bus = start_session(thunar)
    desktop = Atspi.get_desktop(0)
    test_portal_save_as_numbering_and_trash(bus, desktop)
    test_thunar_copy_move_and_merge(thunar, bus, desktop)
    test_create_conflicts(bus, desktop)
    test_delete_and_undo(bus, desktop)
    print("PASS: Portal and Thunar conflict handling, Trash failures, creation, deletion, Undo and Redo.")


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
