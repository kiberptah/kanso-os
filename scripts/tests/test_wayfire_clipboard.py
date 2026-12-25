#!/usr/bin/env python3
"""scripts/run-isolated-session.py -- python3 scripts/tests/test_wayfire_clipboard.py /path/to/electron

Use a standalone Electron runtime (tested with 44.10.1), foot, wl-clipboard and Kanso Wayfire.
"""
import json
import os
from pathlib import Path
import select
import subprocess
import sys

if __package__:
    from .test_sfwbar_wayfire_session import call, wait_for, wayfire_session
else:
    from test_sfwbar_wayfire_session import call, wait_for, wayfire_session


def exercise(client, control):
    def command(name):
        print(name, file=client.stdin, flush=True)
        if not select.select([client.stdout], [], [], 5)[0]:
            raise RuntimeError(f"Electron timed out on {name}")
        return json.loads(client.stdout.readline())

    def key(letter):
        for name, pressed in [("LEFTCTRL", True), (letter, True),
                              (letter, False), ("LEFTCTRL", False)]:
            call(control, "stipc/feed_key", key="KEY_" + name, state=pressed)

    def seat():
        return subprocess.run(["wl-paste", "-n"], capture_output=True,
                              text=True, timeout=3).stdout

    def publish(value):
        subprocess.run(["wl-copy", value], check=True, timeout=3)
        wait_for(lambda: seat() == value, f"external copy {value}")

    def paste(value):
        command("clear")
        key("V")
        wait_for(lambda: command("read")["field"] == value, f"Ctrl+V of {value}")

    wait_for(lambda: command("read")["focused"], "Electron focus")
    publish("start")
    wait_for(lambda: command("read")["clipboard"] == "start", "initial offer")
    view = wait_for(lambda: next((v for v in call(control, "window-rules/list-views")
                                  if v["mapped"] and v["activated"]), None), "focused window")
    rect = view["geometry"]
    call(control, "stipc/move_cursor", x=rect["x"] + rect["width"] // 2,
         y=rect["y"] + rect["height"] // 2)
    call(control, "stipc/feed_button", combo="BTN_LEFT", mode="full")
    wait_for(lambda: seat() == "button", "button copy")
    with subprocess.Popen(["foot", "sleep", "15"]) as terminal:
        try:
            wait_for(lambda: not command("read")["focused"], "focus away")
            publish("background")
        finally:
            terminal.terminate()
            terminal.wait(timeout=5)
    wait_for(lambda: command("read")["focused"], "focus return")
    paste("background")
    command("select")
    key("C")
    wait_for(lambda: seat() == "keyboard", "keyboard copy")
    publish("external")
    paste("external")

    # The intervening selection is newer than the last input. The compositor
    # must reject the delayed write and release Electron's local ownership.
    publish("intervening")
    command("write")
    wait_for(lambda: command("read")["clipboard"] == "intervening", "rejected offer cancellation")
    assert seat() == "intervening"
    publish("newer")
    paste("newer")

    # Record input after the external copy but before its owner disappears.
    # Restoring the same clipboard must leave this input usable.
    with subprocess.Popen(["wl-copy", "--foreground", "original"]) as owner:
        try:
            wait_for(lambda: command("read")["clipboard"] == "original", "original offer")
            command("select")
            key("A")
            key("V")
            wait_for(lambda: command("read")["field"] == "original", "input before exit")
        finally:
            owner.terminate()
            owner.wait(timeout=3)
    wait_for(lambda: seat() == "original", "persisted copy")
    command("write")
    wait_for(lambda: seat() == "pending", "delayed copy after owner exit")
    for index in range(8):
        publish(f"rapid-{index}")
    paste("rapid-7")
    print("PASS button, refocus, keyboard, rejected offer, persistence and repeated external copies")


def main():
    with wayfire_session() as (_, display, control, _):
        os.environ["WAYLAND_DISPLAY"] = display
        with subprocess.Popen(
            [sys.argv[1], "--ozone-platform=wayland", "--disable-gpu",
             Path(__file__).with_name("clipboard-electron.cjs").resolve()],
            text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ) as client:
            try:
                exercise(client, control)
            finally:
                client.terminate()
                client.wait(timeout=5)


if __name__ == "__main__":
    main()
