#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_switcher_previews.py BIN_DIR"""

import json
import os
from pathlib import Path
import subprocess
import sys
import time

if __package__:
    from .test_sfwbar_wayfire_session import call, connect, wait_for, wayfire_session
else:
    from test_sfwbar_wayfire_session import call, connect, wait_for, wayfire_session


def exercise(binary, runtime, control, trace):
    def status():
        with connect(runtime / "kanso-switcher.sock") as sock:
            sock.sendall(b'{"op":"status"}\n')
            return json.loads(sock.makefile().readline())

    def key(name, pressed):
        call(control, "stipc/feed_key", key="KEY_" + name, state=pressed)

    def frames(event):
        return sum("ext_image_copy_capture_frame_v1" in line and event in line
                   for line in trace.read_text().splitlines())

    wait_for((runtime / "kanso-switcher.sock").is_socket, "daemon socket")
    wait_for(lambda: status().get("wayfire_state") == "ready", "Wayfire watch")
    wait_for(lambda: len([v for v in call(control, "window-rules/list-views")
                          if v["mapped"] and v["app-id"] == "foot"]) == 6, "six windows")

    for layout in ("vertical", "horizontal"):
        subprocess.run([binary, "layout", layout], check=True)
        # Include the opening tap. Waiting for a status reply between taps
        # hides cases where the next command arrives during first paint.
        windows = json.loads(subprocess.check_output([binary, "list", "--json"]))["windows"]
        key("LEFTALT", True)
        start = time.monotonic()
        for offset in (0, .04, .08):
            time.sleep(max(0, start + offset - time.monotonic()))
            key("TAB", True)
            key("TAB", False)
        wait_for(lambda: status()["selected_index"] == 3, "opening triple tap")
        key("LEFTALT", False)
        wait_for(lambda: not status()["visible"], "triple tap release")
        wait_for(lambda: call(control, "window-rules/get-focused-view").get("info", {}).get("id")
                 == windows[3]["id"], "focus after opening triple tap")
        print(f"PASS {layout} opening triple tap and release")

        # Populate the cache, then close while refresh requests are still pending.
        ready = frames(".ready()")
        subprocess.run([binary, "show"], check=True)
        wait_for(lambda: frames(".ready()") >= ready + 6, "initial thumbnails")
        subprocess.run([binary, "hide"], check=True)
        wait_for(lambda: not status()["visible"], "hidden switcher")
        count = frames(".capture()")
        time.sleep(.2)
        assert frames(".capture()") == count, "preview work survived hide"

        # A warm opening and rapid steps should use the cached thumbnails.
        ready = frames(".ready()")
        windows = json.loads(subprocess.check_output([binary, "list", "--json"]))["windows"]
        key("LEFTALT", True)
        for index in (1, 2, 3, 4, 5, 0, 1, 2):
            key("TAB", True)
            key("TAB", False)
            wait_for(lambda: status()["selected_index"] == index, f"step to {index}")
            time.sleep(.02)
        assert frames(".capture()") == count, "captured during rapid navigation"
        wait_for(lambda: frames(".ready()") >= ready + 6, "live previews after pause")
        key("LEFTALT", False)
        wait_for(lambda: not status()["visible"], "Alt release")
        wait_for(lambda: call(control, "window-rules/get-focused-view").get("info", {}).get("id")
                 == windows[2]["id"], "focus on selected window")
        print(f"PASS {layout} cached navigation, wraparound, resume and teardown")

        # Verify reverse Alt+Shift+Tab, native backdrop click-outside cancel, and panel click.
        prev_focus = call(control, "window-rules/get-focused-view").get("info", {}).get("id")
        key("LEFTALT", True)
        key("TAB", True); key("TAB", False)
        wait_for(lambda: status()["visible"] and status()["selected_index"] == 1, f"{layout} open for reverse")
        key("TAB", True); key("TAB", False)
        wait_for(lambda: status()["selected_index"] == 2, f"{layout} forward to 2")
        key("LEFTSHIFT", True)
        key("TAB", True); key("TAB", False)
        key("LEFTSHIFT", False)
        wait_for(lambda: status()["selected_index"] == 1, f"{layout} reverse to 1")
        call(control, "stipc/move_cursor", x=10.0, y=10.0)
        time.sleep(0.04)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        wait_for(lambda: not status()["visible"], f"{layout} backdrop cancel")
        key("LEFTALT", False)
        wait_for(lambda: call(control, "window-rules/get-focused-view").get("info", {}).get("id")
                 == prev_focus, f"{layout} backdrop cancel restored focus")
        subprocess.run([binary, "show"], check=True)
        wait_for(lambda: status()["visible"], f"{layout} show for panel click")
        panel_box = []

        def find_panel():
            for v in call(control, "window-rules/list-views"):
                if v.get("app-id") == "kanso-switcher" and v.get("mapped"):
                    panel_box.append(v)
                    return True
            return False

        wait_for(find_panel, f"{layout} mapped switcher panel")
        rect = panel_box[0]["geometry"]
        call(control, "stipc/move_cursor", x=rect["x"] + rect["width"] / 2.0,
             y=rect["y"] + rect["height"] / 2.0)
        time.sleep(0.04)
        call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
        wait_for(lambda: not status()["visible"], f"{layout} panel click activate")
        print(f"PASS {layout} reverse, backdrop cancel and panel click")

    # Wayfire sends per-view geometry before the workspace notification.
    # Compare the actual panel with a fresh query after leaving and returning.
    output = call(control, "window-rules/list-outputs")[0]
    for y in (1, 0, 1, 0):
        call(control, "vswitch/set-workspace", **{"output-id": output["id"], "x": 0, "y": y})
        wait_for(lambda: call(control, "window-rules/list-outputs")[0]["workspace"]["y"] == y,
                 f"workspace {y}")
        expected = 6 if y == 0 else 0
        wait_for(lambda: json.loads(subprocess.check_output([binary, "list", "--json"]))["count"]
                 == expected, f"{expected} current workspace windows")
        for flag, count in ((None, expected), ("--all-workspaces", 6), (None, expected)):
            subprocess.run([binary, "show"] + ([flag] if flag else []), check=True)
            panel = status()
            assert (panel["window_count"] or 0) == count, panel
            assert panel["visible"] == bool(count), panel
            subprocess.run([binary, "hide"], check=True)
    print("PASS workspace round trip preserves all six windows")


def main():
    directory = Path(sys.argv[1]).resolve()
    binary = directory / "kanso-switcher"
    config = f"""[core]
vheight = 2
[command]
binding_switcher_next = <alt> KEY_TAB
binding_switcher_prev = <alt> <shift> KEY_TAB
command_switcher_next = "{binary}" next
command_switcher_prev = "{binary}" prev
"""
    with wayfire_session(extra_plugins="command ext-toplevel shortcuts-inhibit vswitch", extra_config=config) as session:
        runtime, display, control, path = session
        os.environ.update(WAYLAND_DISPLAY=display, WAYFIRE_SOCKET=str(path))
        trace = runtime / "preview.log"
        processes = []
        try:
            # Only the private compositor sees the simulated Alt key.
            with trace.open("w") as output:
                processes.append(subprocess.Popen([
                    "bwrap", "--bind", "/", "/", "--tmpfs", "/dev/input", "--",
                    directory / "kanso-switcher-daemon",
                ], env=dict(os.environ, WAYLAND_DEBUG="client"), stderr=output))
            for i in range(6):
                processes.append(subprocess.Popen(["foot", "-T", f"Preview {i}", "sleep", "60"],
                                                  stderr=subprocess.DEVNULL))
            exercise(binary, runtime, control, trace)
        finally:
            if (runtime / "kanso-switcher.sock").is_socket():
                subprocess.run([binary, "quit"], timeout=3)
            for proc in processes:
                proc.terminate()
                proc.wait(timeout=3)


if __name__ == "__main__":
    main()
