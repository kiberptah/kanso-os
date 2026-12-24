#!/usr/bin/env python3
"""Exercise the launcher CLI, GTK daemon and notification path on a private display.

scripts/run-isolated-session.py -- python3 scripts/tests/test_launcher_session.py DIRECTORY_WITH_BINARIES
"""

import json
import os
from pathlib import Path
import select
import shutil
import socket
import subprocess
import sys
import threading
import time


def wait_for(predicate):
    for _ in range(125):
        if result := predicate():
            return result
        time.sleep(0.04)
    raise RuntimeError(f"timed out waiting for {predicate}")


def exercise(binaries: Path, runtime: Path):
    from gi.repository import Gio, GLib

    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    name = "org.freedesktop.Notifications"
    result = bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "RequestName", GLib.Variant("(su)", (name, 4)), None, Gio.DBusCallFlags.NONE, 1500, None,
    )
    assert result.unpack() == (1,)
    messages = []

    def notify(_bus, _sender, _path, _iface, _method, args, request):
        messages.append(args.unpack())
        request.return_value(GLib.Variant("(u)", (1,)))

    signature = ["s", "u", "s", "s", "s", "as", "a{sv}", "i"]
    info = Gio.DBusNodeInfo.new_for_xml(
        f'<node><interface name="{name}"><method name="Notify">'
        + "".join(f'<arg type="{t}" direction="in"/>' for t in signature)
        + '<arg type="u" direction="out"/></method></interface></node>'
    )
    bus.register_object("/org/freedesktop/Notifications", info.interfaces[0], notify, None, None)

    applications = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    applications.mkdir(exist_ok=True)
    desktop = "org.test.LaunchFailure.desktop"
    (applications / desktop).write_text(
        f"[Desktop Entry]\nType=Application\nName=Probe <b>failure</b>\nPath={runtime}\n"
        f"Exec={runtime}/test-fail PRIVATE_ARG\nActions=new-window;\n\n"
        f"[Desktop Action new-window]\nName=New Window\nExec={runtime}/test-good\n"
    )
    for name, hints in {
        "Single": "SingleMainWindow=true",
        "Unknown": "",
        "Ignored": "Actions=new-window;\n[Desktop Action new-window]\n"
                   f"Exec={runtime}/no-window IgnoredAction",
        "Multi": "Actions=new-window;\n[Desktop Action new-window]\n"
                 "Exec=foot --app-id=probe-app sleep 25",
    }.items():
        (applications / f"test-{name}.desktop").write_text(
            f"[Desktop Entry]\nType=Application\nName={name}\nStartupWMClass=Probe-App\n"
            f"Exec={runtime}/no-window {name}\n{hints}\n"
        )
    # The disposable D-Bus has no systemd user manager. Preserve the argv
    # boundary and inherit stderr exactly as a successful scope launch would.
    for name, body in {
        "systemd-run": 'test "$1" = --user && test "$2" = --scope || exit 44\n'
                       'while [ "$1" != -- ]; do shift; done\nshift\nexec "$@"',
        "test-fail": "echo $$ > fail.pid; echo PRIVATE_STDERR >&2\necho failed >> calls\nexit 9",
        "no-window": f'echo "$1" >> {runtime}/activations',
        "test-good": 'echo "${GTK_USE_PORTAL-unset}" > child-portal\necho action >> calls',
    }.items():
        helper = runtime / name
        helper.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        helper.chmod(0o700)

    env = dict(os.environ, PATH=f"{runtime}:{os.environ['PATH']}")
    daemon = binaries / "kanso-launcher-daemon"

    def client(*args, expected=0):
        result = subprocess.run([binaries / "kanso-launcher", *args], env=env,
                                capture_output=True, timeout=5)
        assert result.returncode == expected, result
        return result.stdout

    def received():
        context = GLib.MainContext.default()
        while context.pending():
            context.iteration(False)
        return bool(messages)

    # Direct launches preserve argv and never send executable paths over launcher IPC.
    # The probe only inspects the environment and needs no actual X server.
    client("xwayland", "--", "true", expected=1)
    probe = subprocess.run(
        [binaries / "kanso-launcher", "xwayland", "--", sys.executable, "-c",
         "import json, os, sys; print(json.dumps([os.getenv(k) for k in "
         "('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'GDK_BACKEND')] + sys.argv[1:]))",
         "two words", "--dry-run", "$HOME"],
        env=dict(env, DISPLAY="test-only", WAYLAND_SOCKET="7"), capture_output=True,
        timeout=5, check=True,
    )
    assert json.loads(probe.stdout) == ["test-only", None, None, "x11", "two words", "--dry-run", "$HOME"]
    assert not (runtime / "kanso-launcher.sock").exists()
    print("PASS standalone XWayland environment, missing display and argument boundaries")

    client("launch", desktop, expected=3)
    log = runtime / "stderr"
    with log.open("w") as stderr:
        proc = subprocess.Popen([daemon], env=env, stderr=stderr)
        try:
            sock = runtime / "kanso-launcher.sock"
            wait_for(sock.is_socket)
            assert json.loads(client("status", "--json"))["running"]
            inode = sock.stat().st_ino
            subprocess.run([daemon], env=env, check=True, timeout=4)
            assert sock.stat().st_ino == inode
            client("launch", "org.test.Unknown.desktop", expected=3)
            client("launch", desktop, "--action", "invalid", expected=3)
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as feedback:
                feedback.bind(str(runtime / ("kanso-launch-" + os.environ["WAYLAND_DISPLAY"])))
                client("launch", desktop)
                wait_for(received)
                assert (runtime / "fail.pid").is_file()
                helper = runtime / "gio-test"
                helper.write_text(f"#!/bin/sh\necho $$ > {runtime}/gio.pid\n")
                helper.chmod(0o700)
                entry = runtime / "gio-test.desktop"
                entry.write_text(f"[Desktop Entry]\nType=Application\nName=GIO test\nExec={helper}\n")
                subprocess.run(["gio", "launch", entry], env=env, check=True, timeout=4)
                wait_for((runtime / "gio.pid").is_file)
                assert not select.select([feedback], [], [], .3)[0], "unexpected pointer ring request"
                print("PASS launcher and GIO launches without pointer ring requests")
            assert "PRIVATE" not in repr(messages) and "<" not in messages[0][3]
            assert "PRIVATE_STDERR" in log.read_text()
            client("launch", desktop, "--action", "new-window")
            wait_for(lambda: (runtime / "calls").read_text() == "failed\naction\n")
            assert (runtime / "child-portal").read_text().strip() == env.get("GTK_USE_PORTAL", "unset")
            exercise_activation(client, runtime)
            exercise_search(client, runtime)
            client("quit")
            assert proc.wait(timeout=4) == 0
            assert received() and len(messages) == 1
            assert not sock.exists()
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=4)

    # Uncertain IPC (accepted request, closed without reply) must exit 4.
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as srv:
        srv.bind(str(sock))
        srv.listen(1)

        def drop_reply():
            conn, _ = srv.accept()
            with conn:
                conn.recv(4096)

        worker = threading.Thread(target=drop_reply, daemon=True)
        worker.start()
        client("launch", "--", desktop, expected=4)
        worker.join(timeout=3)
    sock.unlink(missing_ok=True)

    # Verify sfwbar's taskbar launch helper notifies on uncertain exit 4 but not exit 1.
    if shutil.which("cc") and shutil.which("pkg-config"):
        flags = subprocess.run(
            ["pkg-config", "--cflags", "--libs", "gio-unix-2.0"],
            capture_output=True, text=True,
        )
        if flags.returncode == 0:
            repo_root = Path(__file__).resolve().parents[2]
            sys.path.insert(0, str(repo_root))
            from scripts.tests.test_sfwbar_launch import extract_new_file

            code = extract_new_file(
                (repo_root / "packages/sfwbar/taskbar-launch.patch").read_text(encoding="utf-8"),
                "src/appinfo-launch.h",
            )
            probe_src = (
                "#include <gio/gdesktopappinfo.h>\n"
                "static GDesktopAppInfo *app_info_desktop_resolve(const gchar *a, const gchar *d)"
                " { (void)a; return g_desktop_app_info_new(d); }\n"
                "static void exec_cmd(const gchar *c) { (void)c; }\n"
                "static void exec_launch(GDesktopAppInfo *a) { (void)a; }\n"
                "static gboolean app_info_launch_desktop_action(GDesktopAppInfo *a, const gchar *act)"
                " { (void)a; (void)act; return FALSE; }\n"
                + code
                + "\nstatic gboolean quit_loop(gpointer loop) { g_main_loop_quit(loop); return G_SOURCE_REMOVE; }\n"
                "int main(int argc, char **argv) {\n"
                "  GMainLoop *loop = g_main_loop_new(NULL, FALSE);\n"
                "  g_assert_true(app_info_launch_app_impl(NULL, argv[1], FALSE));\n"
                "  g_timeout_add(200, quit_loop, loop);\n"
                "  g_main_loop_run(loop);\n"
                "  g_main_loop_unref(loop);\n"
                "  return 0;\n"
                "}\n"
            )
            probe = runtime / "sfwbar-notify-probe"
            subprocess.run(
                ["cc", "-Wall", "-Werror", "-x", "c", "-", "-o", probe, *flags.stdout.split()],
                input=probe_src, text=True, check=True,
            )
            stub_dir = runtime / "stub-bin"
            stub_dir.mkdir(exist_ok=True)
            stub = stub_dir / "kanso-launcher"
            for code_val in (1, 4):
                stub.write_text(f"#!/bin/sh\nexit {code_val}\n", encoding="utf-8")
                stub.chmod(0o700)
                probe_env = dict(os.environ, PATH=f"{stub_dir}:{os.environ['PATH']}")
                probe_proc = subprocess.Popen(
                    [probe, desktop], env=probe_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
                )
                wait_for(lambda p=probe_proc: (received(), p.poll() is not None)[1])
                assert probe_proc.wait(timeout=1) == 0, probe_proc.stderr.read()
                received()
                if code_val == 1:
                    assert len(messages) == 1, f"unexpected duplicate notify on exit 1: {messages}"
                else:
                    wait_for(lambda: (received(), len(messages) == 2)[1])
                    assert "PRIVATE" not in repr(messages[1]) and "<" not in messages[1][3]
                    assert "Could not confirm application launch" in messages[1][4]
    print("PASS launcher IPC, socket ownership, desktop actions and sanitized startup failure")


def exercise_activation(client, runtime):
    from test_sfwbar_wayfire_session import call, connect

    calls = runtime / "activations"
    with connect(os.environ["WAYFIRE_SOCKET"]) as control:
        def windows():
            return [v for v in call(control, "window-rules/list-views")
                    if v["app-id"] == "probe-app" and v["mapped"]]

        def minimized():
            call(control, "wm-actions/set-minimized", id=original, state=True)
            wait_for(lambda: windows()[0]["minimized"])

        def restored():
            return any(v["id"] == original and not v["minimized"] and v["activated"]
                       for v in windows())

        # The cold launch must use Exec even with a new-window action.
        client("launch", "test-Multi.desktop")
        wait_for(lambda: calls.exists() and calls.read_text() == "Multi\n")
        with subprocess.Popen(["foot", "--app-id=probe-app", "--title=Moonstone", "sleep", "25"]) as first:
            try:
                original = wait_for(windows)[0]["id"]
                minimized()
                client("launch", "test-Single.desktop")
                wait_for(restored)
                time.sleep(0.15)
                assert calls.read_text() == "Multi\n"
                minimized()
                # The title is unique to the window. Restoring it must not
                # invoke the application or any of its desktop actions.
                client("show")
                wait_for(lambda: any(v["app-id"] == "kanso-launcher" and v["mapped"]
                                     for v in call(control, "window-rules/list-views")))
                time.sleep(0.3)
                for key in [*"MOONSTONE", "ENTER"]:
                    for pressed in (True, False):
                        call(control, "stipc/feed_key", key=f"KEY_{key}", state=pressed)
                wait_for(restored)
                assert calls.read_text() == "Multi\n"
                print("PASS focused minimized window by title without launching a new instance")
                time.sleep(0.2)
                minimized()
                # Click the search result in the actual layer-shell launcher.
                client("show")
                panel = wait_for(lambda: next((v["geometry"] for v in call(
                    control, "window-rules/list-views"
                ) if v["app-id"] == "kanso-launcher" and v["mapped"]), None))
                time.sleep(0.3)
                for char in "UNKNOWN":
                    for pressed in (True, False):
                        call(control, "stipc/feed_key", key=f"KEY_{char}", state=pressed)
                time.sleep(0.15)
                call(control, "stipc/move_cursor", x=panel["x"] + 135, y=panel["y"] + 134)
                time.sleep(0.05)
                call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
                wait_for(restored)
                assert calls.read_text() == "Multi\nUnknown\n"
                minimized()
                client("launch", "test-Ignored.desktop")
                wait_for(restored)
                assert calls.read_text() == "Multi\nUnknown\nIgnoredAction\n"
                client("launch", "test-Multi.desktop")
                wait_for(lambda: any(v["id"] != original and v["activated"] for v in windows()))
                time.sleep(0.75)
                assert len(windows()) == 2 and not restored()
                assert calls.read_text() == "Multi\nUnknown\nIgnoredAction\n"
                print("PASS cold launch, single-window restore, search click, ignored action and new window")
            finally:
                first.terminate()


def exercise_search(client, runtime):
    from test_sfwbar_wayfire_session import call, connect

    # This helper replaces browser handoff only inside the disposable session.
    opened = runtime / "opened"
    helper = runtime / "gio"
    helper.write_text(f'#!/bin/sh\n[ "$1" = open ] && [ "$#" = 2 ] && echo "$2" > {opened}\n')
    helper.chmod(0o700)
    settings = Path(os.environ["XDG_CONFIG_HOME"]) / "kanso/launcher-search.json"
    settings.parent.mkdir(exist_ok=True)
    with connect(os.environ["WAYFIRE_SOCKET"]) as control:
        def feed(keys):
            for key in keys:
                for pressed in (True, False):
                    call(control, "stipc/feed_key", key=f"KEY_{key}", state=pressed)

        def query(text):
            client("show")
            time.sleep(0.3)
            feed(["SPACE" if char == " " else char for char in text])

        import gi
        gi.require_version("GdkPixbuf", "2.0")
        from gi.repository import GdkPixbuf

        pixbuf = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, True, 8, 16, 8)
        pixbuf.fill(0x1177CCFF)
        _, png = pixbuf.save_to_bufferv("png", [], [])
        subprocess.run(["wl-copy", "-t", "image/png"], input=png, check=True, timeout=3)
        time.sleep(0.35)
        for clip in ("first sample", "second sample"):
            subprocess.run(["wl-copy"], input=clip.encode(), check=True, timeout=3)
            time.sleep(0.35)
        client("show", "--mode", "clipboard")
        time.sleep(0.3)
        feed("FIRST")
        feed(["ENTER"])
        wait_for(lambda: subprocess.check_output(["wl-paste", "-n"], timeout=2) == b"first sample")
        wait_for(lambda: not json.loads(client("status", "--json"))["visible"])
        client("show", "--mode", "clipboard")
        time.sleep(0.3)
        feed([*"PNG", "ENTER"])
        wait_for(lambda: not json.loads(client("status", "--json"))["visible"])
        assert subprocess.check_output(["wl-paste", "-n", "-t", "image/png"], timeout=2) == png
        print("PASS clipboard search and exact text and PNG restore on Enter")

        settings.write_text(json.dumps({"translate": ["say", "tx"]}))
        client("reload")
        query("TX JP GOOD MORNING")
        assert not opened.exists()
        feed(["ENTER"])
        wait_for(opened.is_file)
        assert opened.read_text().strip() == (
            "https://translate.google.com/?sl=auto&tl=ja&text=good%20morning&op=translate"
        )
        print("PASS custom translation shortcut and browser handoff on Enter")

        opened.unlink()
        destination = runtime / "settings-destination"
        setup = runtime / "kanso-settings"
        setup.write_text(f'#!/bin/sh\n[ "$#" = 2 ] && echo "$1 $2" > {destination}\n')
        setup.chmod(0o700)
        settings.write_text(json.dumps({"ai": ["ask"]}))
        client("reload")
        query("ASK PRIVATE QUESTION")
        feed(["ENTER"])
        wait_for(destination.is_file)
        assert destination.read_text().strip() == "--page launcher#ai"
        assert not opened.exists()
        print("PASS unassigned assistant opens only the Settings link")

        settings.write_text(json.dumps({"ai": ["ask"], "default_assistant": "demo", "assistants": [
            {"name": "Demo", "aliases": ["demo"], "url": "https://assistant.invalid/"}
        ]}))
        client("reload")
        query("ASK HELLO WORLD")
        time.sleep(0.15)
        assert not opened.exists()
        feed(["ENTER"])
        wait_for(opened.is_file)
        assert opened.read_text().strip() == "https://assistant.invalid/"
        assert not json.loads(client("status", "--json"))["visible"]
        if shutil.which("wl-paste"):
            assert subprocess.check_output(["wl-paste", "--no-newline"], timeout=3) == b"hello world"
        print("PASS default assistant copies on Enter and opens a prompt-free URL")

        # Inspect the single debounced POST and supply a local translation.
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            server.listen()
            server.settimeout(4)
            endpoint = f"http://127.0.0.1:{server.getsockname()[1]}/translate"
            settings.write_text(json.dumps({"inline_url": endpoint}))
            client("reload")
            query("TR JAPANESE CAT")
            conn, _ = server.accept()
            with conn, conn.makefile("rb") as incoming:
                conn.settimeout(2)
                assert incoming.readline().startswith(b"POST /translate ")
                headers = dict(line.strip().split(b": ", 1) for line in iter(incoming.readline, b"\r\n"))
                body = json.loads(incoming.read(int(headers[b"Content-Length"])))
                assert body == {"target": "ja", "source": "auto", "format": "text", "q": "cat"}
                reply = json.dumps({"translatedText": "猫"}).encode()
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n" + reply)
            time.sleep(0.2)
            feed(["ENTER"])
            assert not select.select([server], [], [], 0.1)[0]
            assert json.loads(client("status", "--json"))["visible"]
        if shutil.which("wl-paste"):
            result = subprocess.check_output(["wl-paste", "--no-newline"], timeout=3)
            assert result.decode() == "猫", result
        print("PASS inline translation copies without closing")

        # Keep typing in the same launcher after copying. The first Escape
        # clears the query and the second dismisses the launcher.
        feed(["ESC"])
        assert json.loads(client("status", "--json"))["visible"]
        theme = runtime / "kanso-theme-toggle"
        toggled = runtime / "theme-toggled"
        theme.write_text(f"#!/bin/sh\ntouch {toggled}\n")
        theme.chmod(0o700)
        feed([*"TOGGLE", "SPACE", *"THEME", "ENTER"])
        wait_for(toggled.is_file)
        assert json.loads(client("status", "--json"))["visible"]
        feed(["ESC", "ESC"])
        wait_for(lambda: not json.loads(client("status", "--json"))["visible"])
        print("PASS in-place theme action and explicit dismissal after copy")
        history = Path(os.environ["XDG_STATE_HOME"]) / "kanso/launcher-usage.json"
        assert all(name.endswith(".desktop") for name in json.loads(history.read_text()))


def main():
    runtime = Path(os.environ["XDG_RUNTIME_DIR"]).resolve()
    if str(runtime) != os.environ.get("KANSO_ISOLATED_SESSION") or not runtime.match("/tmp/kanso-test-*/run"):
        raise RuntimeError("run inside scripts/run-isolated-session.py")
    conf = runtime / "headless.ini"
    conf.write_text("[core]\nplugins = autostart ipc ipc-rules wm-actions stipc\nxwayland = false\n"
                    "[autostart]\nautostart_wf_shell = false\n")
    os.environ["WAYFIRE_SOCKET"] = str(runtime / "control.sock")
    env = dict(os.environ, _WAYFIRE_SOCKET=os.environ["WAYFIRE_SOCKET"], WLR_BACKENDS="headless",
               WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="gles2",
               WLR_RENDER_DRM_DEVICE=os.getenv("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128"))
    compositor = subprocess.Popen(["wayfire", "-d", "-c", conf], env=env, stdout=subprocess.DEVNULL)
    try:
        display = wait_for(lambda: next((s for s in runtime.glob("wayland-*") if s.is_socket()), None))
        wait_for(Path(os.environ["WAYFIRE_SOCKET"]).is_socket)
        os.environ["WAYLAND_DISPLAY"] = display.name
        exercise(Path(sys.argv[1]).resolve(strict=True), runtime)
    finally:
        compositor.terminate()
        compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
