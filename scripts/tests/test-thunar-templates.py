#!/usr/bin/env python3
"""End-to-end headless Wayfire test for Thunar Create Document templates.

Verifies:
1. kanso-migrate-user-config.py seeds the 0-byte Text File.txt template into
   XDG_TEMPLATES_DIR cleanly.
2. Right-clicking empty space in Thunar -> Create Document lists Text File.txt
   (plus any user-added 0-byte templates like Notes.md) and Empty File with no
   GTK/GLib criticals (G_DEBUG=fatal-criticals).
3. Activating Text File.txt opens the Create Document dialog with only the stem
   in the editable text field (fully selected) and ".txt" shown as a non-editable
   label to its right, creating a clean 0-byte .txt file (and avoiding duplicate
   ".txt.txt" if the user explicitly types ".txt").
4. Repeated creation increments the stem cleanly ("Text File" -> "Text File 1")
   with ".txt" beside it, and Empty File keeps an unrestricted single entry.

Usage: scripts/tests/test-thunar-templates.py [path-to-thunar] [--screenshots-dir DIR]
"""

import argparse
import importlib.util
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
        raise SystemExit(
            subprocess.call(
                [
                    ROOT / "scripts/run-isolated-session.py",
                    "--",
                    "env",
                    "LC_ALL=C.UTF-8",
                    "timeout",
                    "90",
                    sys.executable,
                    *sys.argv,
                ]
            )
        )

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

V = GLib.Variant
children = []
ipc = runpy.run_path(str(ROOT / "configs/bin/kanso-kill-app"))["wayfire_ipc_call"]


def wayfire(method, **data):
    result = ipc(os.environ["WAYFIRE_SOCKET"], method, data)
    assert result is not None and "error" not in result, (method, result)
    return result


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


def find(root, name, role=None):
    try:
        r = root.get_role()
        n = root.get_name()
    except GLib.Error:
        return None
    if (role is None or r == role) and (name is None or n == name):
        return root
    try:
        count = root.get_child_count()
    except GLib.Error:
        return None
    for i in range(count):
        try:
            child = root.get_child_at_index(i)
        except GLib.Error:
            continue
        if child and (match := find(child, name, role)):
            return match
    return None


def find_contains(root, substring, role=None):
    try:
        r = root.get_role()
        n = root.get_name() or ""
    except GLib.Error:
        return None
    if (role is None or r == role) and substring in n:
        return root
    try:
        count = root.get_child_count()
    except GLib.Error:
        return None
    for i in range(count):
        try:
            child = root.get_child_at_index(i)
        except GLib.Error:
            continue
        if child and (match := find_contains(child, substring, role)):
            return match
    return None


def find_thunar_app(desktop):
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and "thunar" in (app.get_name() or "").lower():
            return app
    return None


def activate_menu_item_keyboard(submenu, target_name: str):
    """Select and press Enter on a menu item inside an already-opened GTK submenu."""
    items = []
    for i in range(submenu.get_child_count()):
        c = submenu.get_child_at_index(i)
        if c and c.get_role() == Atspi.Role.MENU_ITEM:
            items.append(c.get_name() or "")
    assert target_name in items, (target_name, items)
    idx = items.index(target_name)
    # Open submenu with Right arrow (focuses first item), then Down idx times, then Enter.
    press("KEY_RIGHT")
    time.sleep(0.1)
    for _ in range(idx):
        press("KEY_DOWN")
        time.sleep(0.04)
    press("KEY_ENTER")
    time.sleep(0.15)


def press(*keys):
    for key in keys:
        wayfire("stipc/feed_key", key=key, state=True)
    for key in reversed(keys):
        wayfire("stipc/feed_key", key=key, state=False)


def seed_templates(config: Path) -> Path:
    (config / "user-dirs.dirs").write_text(
        'XDG_DESKTOP_DIR="$HOME/Desktop"\nXDG_TEMPLATES_DIR="$HOME/Templates"\n',
        encoding="utf-8",
    )
    spec = importlib.util.spec_from_file_location(
        "kanso_migrate_user_config",
        ROOT / "configs/lib/kanso-migrate-user-config.py",
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    state_dir = Path(os.environ["XDG_STATE_HOME"]) / "kanso" / "migrations"
    rc = mod.run_thunar_templates_migration(
        config,
        Path.home(),
        state_dir,
        dry_run=False,
        quiet=True,
        templates_source_dir=ROOT / "configs/templates",
    )
    assert rc == 0
    templates_dir = Path.home() / "Templates"
    assert (templates_dir / "Text File.txt").is_file()
    assert (templates_dir / "Text File.txt").read_bytes() == b""
    # Also drop a second 0-byte template to exercise general zerosize icon resolution.
    (templates_dir / "Notes.md").write_bytes(b"")
    return templates_dir


def open_create_document_submenu(win, desktop):
    view = wait_for("Thunar view", lambda: [v for v in wayfire("window-rules/list-views") if v["mapped"] and "Work" in v["title"]])
    g = view[0]["geometry"]
    # Right-click empty space in the details view.
    wayfire("stipc/move_cursor", x=float(g["x"] + g["width"] - 80), y=float(g["y"] + g["height"] - 80))
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="press")
    wayfire("stipc/feed_button", combo="BTN_RIGHT", mode="release")
    app = wait_for("Thunar app", lambda: find_thunar_app(desktop))
    create_doc = wait_for("Create Document menu item", lambda: find(app, "Create Document", Atspi.Role.MENU))
    # Navigate with keyboard to Create Document in the top popup menu so submenu opens cleanly.
    menu = create_doc.get_parent()
    idx = 0
    for i in range(menu.get_child_count()):
        c = menu.get_child_at_index(i)
        if c == create_doc:
            break
        if c and c.get_role() in (Atspi.Role.MENU_ITEM, Atspi.Role.MENU, Atspi.Role.CHECK_MENU_ITEM, Atspi.Role.RADIO_MENU_ITEM):
            if c.get_state_set().contains(Atspi.StateType.SENSITIVE) and c.get_state_set().contains(Atspi.StateType.VISIBLE):
                idx += 1
    for _ in range(idx + 1):
        press("KEY_DOWN")
        time.sleep(0.03)
    return create_doc


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("thunar_bin", nargs="?", default="/usr/bin/thunar")
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    args = parser.parse_args()
    thunar = args.thunar_bin
    os.environ.update(GDK_BACKEND="wayland", GIO_USE_VOLUME_MONITOR="unix")
    config = Path(os.environ["XDG_CONFIG_HOME"])
    skel = ROOT / "configs/skel/.config"
    for folder in ("gtk-3.0", "xfce4", "kanso"):
        src = skel / folder
        if src.exists():
            shutil.copytree(src, config / folder)

    seed_templates(config)
    work = Path.home() / "Work"
    work.mkdir()

    wayfire_cfg = RUNTIME / "wayfire.ini"
    wayfire_cfg.write_text(
        """[core]
plugins = autostart ipc ipc-rules stipc
xwayland = false
[autostart]
autostart_wf_shell = false
ready = echo "$WAYLAND_DISPLAY $WAYFIRE_SOCKET" > "$XDG_RUNTIME_DIR/ready"
""",
        encoding="utf-8",
    )
    ready = RUNTIME / "ready"
    with (RUNTIME / "wayfire.log").open("w+") as log:
        launch(
            "wayfire",
            "-c",
            wayfire_cfg,
            log=log,
            WLR_BACKENDS="headless",
            WLR_HEADLESS_OUTPUTS="1",
            WLR_RENDERER="gles2",
            WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"),
        )
        wait_for("Wayfire", lambda: ready.exists() and ready.stat().st_size)
    os.environ["WAYLAND_DISPLAY"], os.environ["WAYFIRE_SOCKET"] = ready.read_text().split()

    os.environ["AT_SPI_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    launch("/usr/lib/at-spi2-registryd")
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    wait_for(
        "at-spi registry",
        lambda: bus.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            V("(s)", ("org.a11y.atspi.Registry",)),
            None,
            Gio.DBusCallFlags.NONE,
            1500,
        )[0],
    )
    Atspi.init()
    desktop = Atspi.get_desktop(0)

    with (RUNTIME / "thunar.log").open("w+") as tlog:
        launch(thunar, str(work), log=tlog, NO_AT_BRIDGE="0", G_DEBUG="fatal-criticals")
        win = wait_for("Thunar Work window", lambda: find_contains(desktop, "Work", Atspi.Role.FRAME))

        # 1. Inspect Create Document submenu and activate Text File.txt.
        submenu = open_create_document_submenu(win, desktop)
        wait_for("Text File.txt menu item", lambda: find(submenu, "Text File.txt", Atspi.Role.MENU_ITEM))
        wait_for("Notes.md menu item", lambda: find(submenu, "Notes.md", Atspi.Role.MENU_ITEM))
        wait_for("Empty File menu item", lambda: find(submenu, "Empty File", Atspi.Role.MENU_ITEM))
        assert find_contains(submenu, "No templates installed") is None

        activate_menu_item_keyboard(submenu, "Text File.txt")
        app = wait_for("Thunar app", lambda: find_thunar_app(desktop))
        dlg = wait_for(
            "Create Document from template dialog",
            lambda: find(app, 'Create Document from template "Text File.txt"', Atspi.Role.DIALOG),
        )
        entry = wait_for("filename entry", lambda: find(dlg, None, Atspi.Role.TEXT))
        ext_lbl = wait_for(".txt extension label", lambda: find(dlg, ".txt", Atspi.Role.LABEL))
        # Editable entry contains only the stem (extension sits as a read-only label to its right).
        assert Atspi.Text.get_text(entry, 0, -1) == "Text File", Atspi.Text.get_text(entry, 0, -1)
        sel = Atspi.Text.get_selection(entry, 0)
        assert (sel.start_offset, sel.end_offset) == (0, len("Text File")), (sel.start_offset, sel.end_offset)
        entry_box = Atspi.Component.get_extents(entry, Atspi.CoordType.WINDOW)
        lbl_box = Atspi.Component.get_extents(ext_lbl, Atspi.CoordType.WINDOW)
        assert lbl_box.x >= entry_box.x + entry_box.width, (entry_box, lbl_box)

        if args.screenshots_dir is not None:
            args.screenshots_dir.mkdir(parents=True, exist_ok=True)
            subprocess.run(["grim", str(args.screenshots_dir / "create-text-file-dialog.png")], check=True)

        for key in ("KEY_M", "KEY_Y", "KEY_SPACE", "KEY_F", "KEY_I", "KEY_L", "KEY_E", "KEY_ENTER"):
            press(key)
        wait_for("my file.txt created", lambda: (work / "my file.txt").is_file())
        assert (work / "my file.txt").read_bytes() == b""

        # Typing ".txt" explicitly must not produce "already.txt.txt".
        submenu = open_create_document_submenu(win, desktop)
        wait_for("Text File.txt for dedup", lambda: find(submenu, "Text File.txt", Atspi.Role.MENU_ITEM))
        activate_menu_item_keyboard(submenu, "Text File.txt")
        dlg = wait_for(
            "dialog for dedup",
            lambda: find(app, 'Create Document from template "Text File.txt"', Atspi.Role.DIALOG),
        )
        for key in (
            "KEY_A", "KEY_L", "KEY_R", "KEY_E", "KEY_A", "KEY_D", "KEY_Y",
            "KEY_DOT", "KEY_T", "KEY_X", "KEY_T", "KEY_ENTER",
        ):
            press(key)
        wait_for("already.txt created", lambda: (work / "already.txt").is_file())
        assert not (work / "already.txt.txt").exists()

        # 2. Default acceptance creates Text File.txt, then Text File 1.txt (entry shows stem only).
        for expected_stem, expected_file in (("Text File", "Text File.txt"), ("Text File 1", "Text File 1.txt")):
            submenu = open_create_document_submenu(win, desktop)
            wait_for(f"Text File.txt for {expected_file}", lambda: find(submenu, "Text File.txt", Atspi.Role.MENU_ITEM))
            activate_menu_item_keyboard(submenu, "Text File.txt")
            dlg = wait_for(
                f"dialog for {expected_file}",
                lambda: find(app, 'Create Document from template "Text File.txt"', Atspi.Role.DIALOG),
            )
            entry = wait_for("entry", lambda: find(dlg, None, Atspi.Role.TEXT))
            assert Atspi.Text.get_text(entry, 0, -1) == expected_stem, Atspi.Text.get_text(entry, 0, -1)
            assert find(dlg, ".txt", Atspi.Role.LABEL) is not None
            press("KEY_ENTER")
            wait_for(f"{expected_file} created", lambda: (work / expected_file).is_file())
            assert (work / expected_file).read_bytes() == b""

        # 3. Empty File keeps an unrestricted single entry with no locked extension label.
        submenu = open_create_document_submenu(win, desktop)
        wait_for("Empty File item", lambda: find(submenu, "Empty File", Atspi.Role.MENU_ITEM))
        activate_menu_item_keyboard(submenu, "Empty File")
        dlg = wait_for("New Empty File dialog", lambda: find(app, "New Empty File...", Atspi.Role.DIALOG))
        assert find(dlg, ".txt", Atspi.Role.LABEL) is None
        press("KEY_ENTER")
        wait_for("New Empty File created", lambda: (work / "New Empty File").is_file())
        assert (work / "New Empty File").read_bytes() == b""

    print("[PASS] Thunar Create Document templates verified end-to-end.")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    finally:
        for proc in reversed(children):
            if proc.poll() is None:
                proc.terminate()
        for proc in reversed(children):
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
